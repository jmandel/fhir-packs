import ctypes, mmap, resource, time, sys
libc = ctypes.CDLL(None, use_errno=True)
N = 40 << 20
m = mmap.mmap(-1, N, flags=mmap.MAP_PRIVATE | mmap.MAP_ANONYMOUS)
addr = ctypes.addressof(ctypes.c_char.from_buffer(m))
def touch():
    f0 = resource.getrusage(resource.RUSAGE_SELF).ru_minflt
    for i in range(0, N, 4096): m[i] = 1
    return resource.getrusage(resource.RUSAGE_SELF).ru_minflt - f0
print('first', touch()); print('again', touch())
adv = int(sys.argv[1]); off = 4096 * int(sys.argv[2]) if len(sys.argv) > 2 else 0
print('madvise', libc.madvise(ctypes.c_void_p(addr + off), ctypes.c_size_t(N - 2 * off), adv))
time.sleep(1.5); print('after', touch())
