#include <linux/anon_inodes.h>
#include <linux/fs.h>
#include <linux/fs_context.h>
#include <linux/highmem.h>
#include <linux/init.h>
#include <linux/miscdevice.h>
#include <linux/mm.h>
#include <linux/module.h>
#include <linux/mount.h>
#include <linux/mutex.h>
#include <linux/pagemap.h>
#include <linux/pseudo_fs.h>
#include <linux/rwsem.h>
#include <linux/slab.h>
#include <linux/uaccess.h>
#include <linux/version.h>
#include <linux/workqueue.h>
#include <linux/completion.h>
#include <linux/xarray.h>

#define VIRTAX_NAME_SIZE 64
#define VIRTAX_NO_SUCH_MEMORY 5
#define VIRTAX_MAGIC 0x76697274

struct virtax_take {
	char memory[VIRTAX_NAME_SIZE];
	u64 size;
	u32 failure;
	u32 reserved;
};

struct virtax_open {
	char layer[VIRTAX_NAME_SIZE];
	u64 size;
	u32 failure;
	u32 reserved;
};

struct virtax_runs {
	u64 runs;
	u64 capacity;
	u64 count;
};

#define VIRTAX_TAKE _IOWR('x', 1, struct virtax_take)
#define VIRTAX_OUTGOING _IOWR('x', 1, struct virtax_open)
#define VIRTAX_INCOMING _IOWR('x', 2, struct virtax_open)
#define VIRTAX_PAGES _IOWR('x', 3, struct virtax_runs)
#define VIRTAX_FINISH _IO('x', 4)

int virtax_host_ready(void);
int virtax_control_ioctl(unsigned int command, void *argument);
void *virtax_memory_take(const char *name, u64 *size, void **inode);
void virtax_memory_give(void *memory);
int virtax_fault(void *memory, u64 offset, struct vm_fault *vmf, bool write, struct page *current_page);
int virtax_storage_open(const char *name, bool incoming, void **layer, u64 *size);
void virtax_storage_close(void *layer, bool incoming);
int virtax_storage_runs(void *layer, u64 to, u64 capacity, u64 *count);
struct page *virtax_storage_page(void *layer, u64 index, struct page *bounce);
int virtax_storage_fill(void *layer, u64 index, struct page **page);
void virtax_storage_finish(void *layer);
void virtax_host_forget(void);

static DEFINE_MUTEX(virtax_mutex);
static struct page *virtax_zero;
static struct vfsmount *virtax_mount;

struct virtax_part {
	struct work_struct work;
	void (*run)(void *context, u32 part, u32 parts);
	void *context;
	u32 part;
	u32 parts;
	atomic_t *left;
	struct completion *done;
};

static void virtax_part_work(struct work_struct *work)
{
	struct virtax_part *part = container_of(work, struct virtax_part, work);

	part->run(part->context, part->part, part->parts);
	if (atomic_dec_and_test(part->left))
		complete(part->done);
}

void virtax_parallel(void (*run)(void *context, u32 part, u32 parts), void *context, u32 parts)
{
	struct virtax_part *work = kcalloc(parts, sizeof(*work), GFP_KERNEL);
	DECLARE_COMPLETION_ONSTACK(done);
	atomic_t left = ATOMIC_INIT(parts);
	u32 part;

	if (!work) {
		for (part = 0; part < parts; part++)
			run(context, part, parts);
		return;
	}
	for (part = 0; part < parts; part++) {
		work[part] = (struct virtax_part){ .run = run, .context = context, .part = part, .parts = parts, .left = &left, .done = &done };
		INIT_WORK(&work[part].work, virtax_part_work);
		queue_work(system_unbound_wq, &work[part].work);
	}
	wait_for_completion(&done);
	kfree(work);
}

void *virtax_alloc(size_t size)
{
	return kvzalloc(size, GFP_KERNEL);
}

void virtax_free(void *pointer)
{
	kvfree(pointer);
}

void virtax_lock(void)
{
	mutex_lock(&virtax_mutex);
}

void virtax_unlock(void)
{
	mutex_unlock(&virtax_mutex);
}

struct mutex *virtax_buckets_new(u32 count)
{
	struct mutex *table = kvmalloc_array(count, sizeof(*table), GFP_KERNEL);
	u32 bucket;

	if (!table)
		return NULL;
	for (bucket = 0; bucket < count; bucket++)
		mutex_init(&table[bucket]);
	return table;
}

void virtax_buckets_free(struct mutex *table)
{
	kvfree(table);
}

void virtax_bucket_lock(struct mutex *table, u32 bucket)
{
	mutex_lock(&table[bucket]);
}

void virtax_bucket_unlock(struct mutex *table, u32 bucket)
{
	mutex_unlock(&table[bucket]);
}

void *virtax_store_new(void)
{
	struct xarray *store = kzalloc(sizeof(*store), GFP_KERNEL);

	if (store)
		xa_init(store);
	return store;
}

void virtax_store_free(struct xarray *store)
{
	unsigned long index;
	void *entry;

	xa_for_each(store, index, entry) {
		if (!xa_is_value(entry))
			put_page(entry);
		cond_resched();
	}
	xa_destroy(store);
	kfree(store);
}

struct page *virtax_store_get(struct xarray *store, u64 index)
{
	void *entry = xa_load(store, index);

	return xa_is_value(entry) ? NULL : entry;
}

bool virtax_store_absent(struct xarray *store, u64 index)
{
	return xa_is_value(xa_load(store, index));
}

struct page *virtax_store_offer(struct xarray *store, u64 index, struct page *page, int *failed)
{
	void *old = xa_cmpxchg(store, index, NULL, page, GFP_KERNEL);

	if (xa_is_err(old)) {
		*failed = xa_err(old);
		return NULL;
	}
	if (!old)
		return page;
	return xa_is_value(old) ? NULL : old;
}

void virtax_store_mark_absent(struct xarray *store, u64 index)
{
	xa_cmpxchg(store, index, NULL, xa_mk_value(0), GFP_KERNEL);
}

bool virtax_store_next(struct xarray *store, u64 *index)
{
	unsigned long found;
	void *entry;

	cond_resched();
	xa_for_each_start(store, found, entry, *index) {
		if (!xa_is_value(entry)) {
			*index = found;
			return true;
		}
	}
	return false;
}

int virtax_store_export(struct xarray *store, struct file *file)
{
	unsigned long index;
	void *entry;
	int error;

	error = vfs_truncate(&file->f_path, 0);
	if (error)
		return error;
	xa_for_each(store, index, entry) {
		loff_t position = (loff_t)index << PAGE_SHIFT;
		void *address;
		ssize_t written;

		if (xa_is_value(entry))
			continue;
		address = kmap_local_page(entry);
		written = kernel_write(file, address, PAGE_SIZE, &position);
		kunmap_local(address);
		if (written != PAGE_SIZE)
			return written < 0 ? written : -EIO;
		cond_resched();
	}
	return vfs_fsync(file, 0);
}

struct page *virtax_page_new(void)
{
	return alloc_page(GFP_HIGHUSER | __GFP_ZERO);
}

void virtax_page_copy(struct page *to, struct page *from)
{
	copy_highpage(to, from);
}

void virtax_page_put(struct page *page)
{
	put_page(page);
}

bool virtax_page_mapped(struct page *page)
{
	return folio_mapped(page_folio(page));
}

struct page *virtax_zero_page(void)
{
	return virtax_zero;
}

#if LINUX_VERSION_CODE >= KERNEL_VERSION(6, 17, 0)
#define VIRTAX_CAN_INSERT 1
vm_fault_t virtax_insert(struct vm_fault *vmf, struct page *page, bool write)
{
	return vmf_insert_page_mkwrite(vmf, page, write);
}
#else
#define VIRTAX_CAN_INSERT 0
vm_fault_t virtax_insert(struct vm_fault *vmf, struct page *page, bool write)
{
	return VM_FAULT_SIGBUS;
}
#endif

struct file *virtax_file_open(const char *path, bool write, u64 *size)
{
	struct file *file = filp_open(path, write ? O_RDWR | O_CREAT | O_LARGEFILE : O_RDONLY | O_LARGEFILE, 0600);

	if (IS_ERR(file))
		return NULL;
	*size = i_size_read(file_inode(file));
	return file;
}

void virtax_file_close(struct file *file)
{
	filp_close(file, NULL);
}

int virtax_file_page(struct file *file, u64 index, struct page *page)
{
	loff_t position = (loff_t)index << PAGE_SHIFT;
	loff_t data = vfs_llseek(file, position, SEEK_DATA);
	void *address;
	ssize_t read;

	if (data == -ENXIO || (data >= 0 && data >= position + PAGE_SIZE))
		return 0;
	address = kmap_local_page(page);
	read = kernel_read(file, address, PAGE_SIZE, &position);
	if (read >= 0 && read < PAGE_SIZE)
		memset(address + read, 0, PAGE_SIZE - read);
	kunmap_local(address);
	return read < 0 ? read : 1;
}

bool virtax_file_data(struct file *file, u64 from, u64 *data, u64 *hole)
{
	loff_t start = vfs_llseek(file, (loff_t)from << PAGE_SHIFT, SEEK_DATA);
	loff_t end;

	if (start < 0)
		return false;
	end = vfs_llseek(file, start, SEEK_HOLE);
	if (end < 0)
		return false;
	*data = start >> PAGE_SHIFT;
	*hole = (end + PAGE_SIZE - 1) >> PAGE_SHIFT;
	return true;
}

void *virtax_inode_new(void)
{
	struct inode *inode = alloc_anon_inode(virtax_mount->mnt_sb);

	return IS_ERR(inode) ? NULL : inode;
}

void virtax_inode_free(struct inode *inode)
{
	iput(inode);
}

void virtax_zap(struct inode *inode, u64 first, u64 count)
{
	unmap_mapping_range(inode->i_mapping, (loff_t)first << PAGE_SHIFT, (loff_t)count << PAGE_SHIFT, 1);
}

int virtax_copy_to_user(u64 to, const void *from, size_t size)
{
	return copy_to_user((void __user *)(uintptr_t)to, from, size) ? -EFAULT : 0;
}

static vm_fault_t virtax_answer(int answer)
{
	if (answer >= 0)
		return answer;
	return answer == -ENOMEM ? VM_FAULT_OOM : VM_FAULT_SIGBUS;
}

static vm_fault_t virtax_memory_fault(struct vm_fault *vmf)
{
	return virtax_answer(virtax_fault(vmf->vma->vm_file->private_data, vmf->pgoff, vmf,
					  vmf->flags & FAULT_FLAG_WRITE, NULL));
}

static vm_fault_t virtax_memory_mkwrite(struct vm_fault *vmf)
{
	return virtax_answer(virtax_fault(vmf->vma->vm_file->private_data, vmf->pgoff, vmf, true, vmf->page));
}

static const struct vm_operations_struct virtax_memory_vm_operations = {
	.fault = virtax_memory_fault,
	.page_mkwrite = virtax_memory_mkwrite,
};

static long virtax_control_unlocked_ioctl(struct file *file, unsigned int command, unsigned long argument)
{
	size_t size = _IOC_SIZE(command);
	void *buffer;
	long result;

	if (_IOC_TYPE(command) != 'x' || _IOC_DIR(command) != (_IOC_READ | _IOC_WRITE))
		return -ENOTTY;
	buffer = kvmalloc(size, GFP_KERNEL);
	if (!buffer)
		return -ENOMEM;
	if (copy_from_user(buffer, (void __user *)argument, size)) {
		result = -EFAULT;
		goto out;
	}
	result = virtax_control_ioctl(command, buffer);
	if ((result == 0 || result == -ENOSPC) && copy_to_user((void __user *)argument, buffer, size))
		result = -EFAULT;
out:
	kvfree(buffer);
	return result;
}

static long virtax_memory_unlocked_ioctl(struct file *file, unsigned int command, unsigned long argument)
{
	struct virtax_take take;
	void *inode;
	void *memory;

	if (command != VIRTAX_TAKE)
		return -ENOTTY;
	if (copy_from_user(&take, (void __user *)argument, sizeof(take)))
		return -EFAULT;
	if (file->private_data)
		return -EBUSY;
	memory = virtax_memory_take(take.memory, &take.size, &inode);
	if (memory) {
		if (cmpxchg(&file->private_data, NULL, memory)) {
			virtax_memory_give(memory);
			return -EBUSY;
		}
		file->f_mapping = ((struct inode *)inode)->i_mapping;
		take.failure = 0;
	} else {
		take.failure = VIRTAX_NO_SUCH_MEMORY;
	}
	return copy_to_user((void __user *)argument, &take, sizeof(take)) ? -EFAULT : 0;
}

static int virtax_memory_mmap(struct file *file, struct vm_area_struct *vma)
{
	if (!file->private_data || !(vma->vm_flags & VM_SHARED))
		return -EINVAL;
	vm_flags_set(vma, VM_DONTEXPAND);
	vma->vm_ops = &virtax_memory_vm_operations;
	return 0;
}

static int virtax_memory_open(struct inode *inode, struct file *file)
{
	file->private_data = NULL;
	return 0;
}

static int virtax_memory_release(struct inode *inode, struct file *file)
{
	if (file->private_data)
		virtax_memory_give(file->private_data);
	return 0;
}

struct virtax_handle {
	void *layer;
	bool incoming;
	bool finished;
	struct rw_semaphore finishing;
};

static int virtax_storage_device_open(struct inode *inode, struct file *file)
{
	file->private_data = NULL;
	return 0;
}

static int virtax_storage_release(struct inode *inode, struct file *file)
{
	struct virtax_handle *handle = file->private_data;

	if (handle) {
		virtax_storage_close(handle->layer, handle->incoming);
		kfree(handle);
	}
	return 0;
}

static long virtax_storage_bind(struct file *file, unsigned long argument, bool incoming)
{
	struct virtax_handle *handle;
	struct virtax_open open;
	void *layer;
	u64 size;
	int answer;

	if (copy_from_user(&open, (void __user *)argument, sizeof(open)))
		return -EFAULT;
	if (READ_ONCE(file->private_data))
		return -EBUSY;
	handle = kzalloc(sizeof(*handle), GFP_KERNEL);
	if (!handle)
		return -ENOMEM;
	answer = virtax_storage_open(open.layer, incoming, &layer, &size);
	if (answer < 0) {
		kfree(handle);
		return answer;
	}
	if (answer > 0) {
		kfree(handle);
		open.failure = answer;
		return copy_to_user((void __user *)argument, &open, sizeof(open)) ? -EFAULT : 0;
	}
	handle->layer = layer;
	handle->incoming = incoming;
	init_rwsem(&handle->finishing);
	if (cmpxchg(&file->private_data, NULL, handle)) {
		virtax_storage_close(layer, incoming);
		kfree(handle);
		return -EBUSY;
	}
	open.size = size;
	open.failure = 0;
	return copy_to_user((void __user *)argument, &open, sizeof(open)) ? -EFAULT : 0;
}

static long virtax_storage_unlocked_ioctl(struct file *file, unsigned int command, unsigned long argument)
{
	struct virtax_handle *handle = READ_ONCE(file->private_data);
	struct virtax_runs runs;
	long answer;

	switch (command) {
	case VIRTAX_OUTGOING:
		return virtax_storage_bind(file, argument, false);
	case VIRTAX_INCOMING:
		return virtax_storage_bind(file, argument, true);
	case VIRTAX_PAGES:
		if (!handle || handle->incoming)
			return -EINVAL;
		if (copy_from_user(&runs, (void __user *)argument, sizeof(runs)))
			return -EFAULT;
		answer = virtax_storage_runs(handle->layer, runs.runs, runs.capacity, &runs.count);
		if ((answer == 0 || answer == -ENOSPC) &&
		    copy_to_user((void __user *)argument, &runs, sizeof(runs)))
			return -EFAULT;
		return answer;
	case VIRTAX_FINISH:
		if (!handle || !handle->incoming)
			return -EINVAL;
		down_write(&handle->finishing);
		handle->finished = true;
		virtax_storage_finish(handle->layer);
		up_write(&handle->finishing);
		return 0;
	default:
		return -ENOTTY;
	}
}

static ssize_t virtax_storage_read(struct file *file, char __user *to, size_t count, loff_t *position)
{
	struct virtax_handle *handle = READ_ONCE(file->private_data);
	struct page *bounce;
	size_t done = 0;
	ssize_t failed = 0;

	if (!handle || handle->incoming || *position < 0)
		return -EINVAL;
	bounce = alloc_page(GFP_KERNEL);
	if (!bounce)
		return -ENOMEM;
	while (done < count) {
		u64 at = *position + done;
		size_t offset = at & (PAGE_SIZE - 1);
		size_t length = min_t(size_t, PAGE_SIZE - offset, count - done);
		struct page *page = virtax_storage_page(handle->layer, at >> PAGE_SHIFT, bounce);
		void *address;
		unsigned long left;

		if (!page) {
			failed = -ENODATA;
			break;
		}
		address = kmap_local_page(page);
		left = copy_to_user(to + done, address + offset, length);
		kunmap_local(address);
		if (left) {
			failed = -EFAULT;
			break;
		}
		done += length;
		cond_resched();
	}
	__free_page(bounce);
	*position += done;
	return done ? done : failed;
}

static ssize_t virtax_storage_write(struct file *file, const char __user *from, size_t count, loff_t *position)
{
	struct virtax_handle *handle = READ_ONCE(file->private_data);
	size_t done = 0;
	ssize_t failed = 0;

	if (!handle || !handle->incoming || *position < 0)
		return -EINVAL;
	down_read(&handle->finishing);
	if (handle->finished) {
		up_read(&handle->finishing);
		return -EPERM;
	}
	while (done < count) {
		u64 at = *position + done;
		size_t offset = at & (PAGE_SIZE - 1);
		size_t length = min_t(size_t, PAGE_SIZE - offset, count - done);
		struct page *page;
		void *address;
		unsigned long left;
		int filled = virtax_storage_fill(handle->layer, at >> PAGE_SHIFT, &page);

		if (filled) {
			failed = filled == -ENOSPC ? -EFBIG : filled;
			break;
		}
		address = kmap_local_page(page);
		left = copy_from_user(address + offset, from + done, length);
		kunmap_local(address);
		if (left) {
			failed = -EFAULT;
			break;
		}
		done += length;
		cond_resched();
	}
	up_read(&handle->finishing);
	*position += done;
	return done ? done : failed;
}

static const struct file_operations virtax_control_operations = {
	.owner = THIS_MODULE,
	.unlocked_ioctl = virtax_control_unlocked_ioctl,
};

static const struct file_operations virtax_memory_operations = {
	.owner = THIS_MODULE,
	.open = virtax_memory_open,
	.release = virtax_memory_release,
	.unlocked_ioctl = virtax_memory_unlocked_ioctl,
	.mmap = virtax_memory_mmap,
};

static const struct file_operations virtax_storage_operations = {
	.owner = THIS_MODULE,
	.open = virtax_storage_device_open,
	.release = virtax_storage_release,
	.unlocked_ioctl = virtax_storage_unlocked_ioctl,
	.read = virtax_storage_read,
	.write = virtax_storage_write,
};

static struct miscdevice virtax_control_device = {
	.minor = MISC_DYNAMIC_MINOR,
	.name = "virtax-control",
	.fops = &virtax_control_operations,
	.mode = 0600,
};

static struct miscdevice virtax_memory_device = {
	.minor = MISC_DYNAMIC_MINOR,
	.name = "virtax-memory",
	.fops = &virtax_memory_operations,
	.mode = 0600,
};

static struct miscdevice virtax_storage_device = {
	.minor = MISC_DYNAMIC_MINOR,
	.name = "virtax-storage",
	.fops = &virtax_storage_operations,
	.mode = 0600,
};

static int virtax_init_fs_context(struct fs_context *context)
{
	return init_pseudo(context, VIRTAX_MAGIC) ? 0 : -ENOMEM;
}

static struct file_system_type virtax_fs = {
	.name = "virtax",
	.init_fs_context = virtax_init_fs_context,
	.kill_sb = kill_anon_super,
};

static int __init virtax_host_init(void)
{
	int error;

	if (!VIRTAX_CAN_INSERT) {
		pr_err("virtax_host: this kernel cannot install a page in a fault with vmf_insert_page_mkwrite; it needs 6.17 or later\n");
		return -ENODEV;
	}
	if (!virtax_host_ready())
		return -ENODEV;
	virtax_zero = alloc_page(GFP_HIGHUSER | __GFP_ZERO);
	if (!virtax_zero)
		return -ENOMEM;
	virtax_mount = kern_mount(&virtax_fs);
	if (IS_ERR(virtax_mount)) {
		error = PTR_ERR(virtax_mount);
		goto zero;
	}
	error = misc_register(&virtax_control_device);
	if (error)
		goto mount;
	error = misc_register(&virtax_memory_device);
	if (error)
		goto control;
	error = misc_register(&virtax_storage_device);
	if (error)
		goto memory;
	return 0;
memory:
	misc_deregister(&virtax_memory_device);
control:
	misc_deregister(&virtax_control_device);
mount:
	kern_unmount(virtax_mount);
zero:
	__free_page(virtax_zero);
	return error;
}

static void __exit virtax_host_exit(void)
{
	misc_deregister(&virtax_storage_device);
	misc_deregister(&virtax_memory_device);
	misc_deregister(&virtax_control_device);
	virtax_host_forget();
	kern_unmount(virtax_mount);
	__free_page(virtax_zero);
}

module_init(virtax_host_init);
module_exit(virtax_host_exit);
MODULE_LICENSE("GPL");
MODULE_DESCRIPTION("virtax: the memory of the machines on a worker, in layers");
