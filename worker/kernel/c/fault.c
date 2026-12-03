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

const struct vm_operations_struct virtax_memory_vm_operations = {
	.fault = virtax_memory_fault,
	.page_mkwrite = virtax_memory_mkwrite,
};
