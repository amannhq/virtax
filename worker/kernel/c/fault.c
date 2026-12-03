#include "virtax.h"

static vm_fault_t virtax_answer(int answer)
{
	if (answer >= 0)
		return answer;
	return answer == -ENOMEM ? VM_FAULT_OOM : VM_FAULT_SIGBUS;
}

/*
 * Every PTE of a region's mapping is made by served() itself, under the
 * page's bucket lock, with vmf_insert_page_mkwrite: a writable one only right
 * after markWritten, so that `written` and freeze, which take and protect
 * pages under the same lock, never miss it. A fault therefore always answers
 * VM_FAULT_NOPAGE or an error. Were it to answer 0 or VM_FAULT_LOCKED, the
 * kernel would install the PTE itself (finish_mkwrite_fault for
 * page_mkwrite) after the bucket lock is released, and `written` could take,
 * protect and clear the page in between: a writable PTE with neither mark,
 * a lost page. Such an answer is refused here as a bug.
 */
static vm_fault_t virtax_installed(int answer)
{
	vm_fault_t fault = virtax_answer(answer);

	if (WARN_ON_ONCE(!(fault & (VM_FAULT_NOPAGE | VM_FAULT_ERROR))))
		return VM_FAULT_SIGBUS;
	return fault;
}

static vm_fault_t virtax_memory_fault(struct vm_fault *vmf)
{
	return virtax_installed(virtax_fault(vmf->vma->vm_file->private_data, vmf->pgoff, vmf,
					     vmf->flags & FAULT_FLAG_WRITE, NULL));
}

static vm_fault_t virtax_memory_mkwrite(struct vm_fault *vmf)
{
	return virtax_installed(virtax_fault(vmf->vma->vm_file->private_data, vmf->pgoff, vmf, true, vmf->page));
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
