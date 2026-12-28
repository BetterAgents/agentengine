/* macOS, bytes for this process at the time of the call. */
#include <mach/mach.h>
#include <stdint.h>

void own_vm(uint64_t *out) {
    task_vm_info_data_t s = {0};
    mach_msg_type_number_t n = TASK_VM_INFO_COUNT;
    if (task_info(mach_task_self(), TASK_VM_INFO, (task_info_t)&s, &n) != KERN_SUCCESS) return;
    out[0] = s.virtual_size;
    out[1] = s.resident_size;
    out[2] = s.internal;
    out[3] = s.external;
    out[4] = s.reusable;
    out[5] = s.compressed;
    out[6] = s.phys_footprint;
    out[7] = s.region_count;
}
