#include "virtax.h"

static vm_fault_t virtax_answer(int answer)
{
	if (answer >= 0)
		return answer;
	return answer == -ENOMEM ? VM_FAULT_OOM : VM_FAULT_SIGBUS;
}

/*
 * How a fault that must wait for room may wait: 1, with no lock held, when
 * the kernel lets it drop its lock and be retried (FAULT_FLAG_ALLOW_RETRY, as
 * user faults have and KVM's get_user_pages); 2, not at all, when it may be
 * retried but not drop its lock (RETRY_NOWAIT: KVM's asynchronous page
 * fault); 0, in place, otherwise. page_mkwrite is always called with neither
 * flag, so it is always 0 there.
 */
u32 virtax_fault_waiting(struct vm_fault *vmf)
{
	if (!(vmf->flags & FAULT_FLAG_ALLOW_RETRY))
		return 0;
	return vmf->flags & FAULT_FLAG_RETRY_NOWAIT ? 2 : 1;
}

/* Drops the fault's lock (its VMA's, or the mmap_lock), as filemap does before it waits. */
void virtax_fault_release(struct vm_fault *vmf)
{
	release_fault_lock(vmf);
}

u32 virtax_fault_retry(void)
{
	return VM_FAULT_RETRY;
}

u32 virtax_fault_nopage(void)
{
	return VM_FAULT_NOPAGE;
}

/*
 * Every PTE of a region's mapping is made by served() itself, under the
 * page's bucket lock, with vmf_insert_page_mkwrite: a writable one only right
 * after markWritten, so that `written` and freeze, which take and protect
 * pages under the same lock, never miss it. A fault therefore always answers
 * VM_FAULT_NOPAGE, VM_FAULT_RETRY (->fault only, having waited for room with
 * its lock dropped, or not waited at all) or an error. Were it to answer 0
 * or VM_FAULT_LOCKED, the kernel would install the PTE itself
 * (finish_mkwrite_fault for page_mkwrite) after the bucket lock is
 * released, and `written` could take, protect and clear the page in
 * between: a writable PTE with neither mark, a lost page. Such an answer is
 * refused here as a bug, and so is RETRY from page_mkwrite, which the kernel
 * would take for success.
 */
static vm_fault_t virtax_installed(int answer, bool may_retry)
{
	vm_fault_t fault = virtax_answer(answer);
	vm_fault_t done = VM_FAULT_NOPAGE | VM_FAULT_ERROR | (may_retry ? VM_FAULT_RETRY : 0);

	if (WARN_ON_ONCE(!(fault & done)))
		return VM_FAULT_SIGBUS;
	return fault;
}

static vm_fault_t virtax_memory_fault(struct vm_fault *vmf)
{
	return virtax_installed(virtax_fault(virtax_taken_memory(vmf->vma->vm_file), vmf->pgoff, vmf,
					     vmf->flags & FAULT_FLAG_WRITE, NULL),
				true);
}

static vm_fault_t virtax_memory_mkwrite(struct vm_fault *vmf)
{
	return virtax_installed(virtax_fault(virtax_taken_memory(vmf->vma->vm_file), vmf->pgoff, vmf, true, vmf->page),
				false);
}

/*
 * Maps nothing: a fault goes on to ->fault. Its being here is what counts.
 * The kernel lets ->fault and ->page_mkwrite run under the per-VMA lock only
 * for vm_ops with a ->map_pages (vmf_can_call_fault); without one, every
 * fault on a region's mapping is retried under the process's mmap_lock, so a
 * fault that waits (for room to put pages away, or for a layer's file) holds
 * up every mmap writer of the process, and every fault queued behind that
 * writer. The fault path takes no mmap_lock and looks at no mm or other VMA:
 * after the VMA's lock it takes the bucket and global mutexes, i_mmap_rwsem
 * (read) for zaps and the page table lock, in that order. Fault-around calls
 * this under rcu_read_lock, so it must not sleep.
 */
static vm_fault_t virtax_memory_map_pages(struct vm_fault *vmf, pgoff_t start, pgoff_t end)
{
	return 0;
}

const struct vm_operations_struct virtax_memory_vm_operations = {
	.fault = virtax_memory_fault,
	.map_pages = virtax_memory_map_pages,
	.page_mkwrite = virtax_memory_mkwrite,
};
