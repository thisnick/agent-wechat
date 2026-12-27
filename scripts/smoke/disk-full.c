// Makes the disk look full to one process, for the soak: loaded with LD_PRELOAD,
// it fails every write that would make a file longer with ENOSPC, as a full
// ext4 disk does, while writes inside a file still succeed. It affects files
// under the folder DISK_FULL_ROOT, and only while the file DISK_FULL_SWITCH
// exists, so space can run out and come back while the process runs. The first
// write refused after that creates the file DISK_FULL_REFUSED. A mounted file
// system of a fixed size would need root on the CI runner.
//
// Build: cc -shared -fPIC -O1 -o disk-full.so disk-full.c -ldl
#define _GNU_SOURCE
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/uio.h>
#include <unistd.h>

#define REAL(name) ((__typeof__(&name))real_symbol(#name))

static void *real_symbol(const char *name) {
  void *symbol = dlsym(RTLD_NEXT, name);
  if (symbol == NULL) abort();
  return symbol;
}

// The size of the file behind `fd` when it is one that can't grow now, or -1.
static off64_t full_at(int fd) {
  const int saved = errno;
  const char *gate = getenv("DISK_FULL_SWITCH");
  const char *root = getenv("DISK_FULL_ROOT");
  off64_t size = -1;
  struct stat64 status;
  if (gate != NULL && root != NULL && faccessat(AT_FDCWD, gate, F_OK, 0) == 0 && fstat64(fd, &status) == 0 &&
      S_ISREG(status.st_mode)) {
    char link[64];
    char path[PATH_MAX];
    snprintf(link, sizeof link, "/proc/self/fd/%d", fd);
    const ssize_t length = readlink(link, path, sizeof path - 1);
    if (length > 0) {
      path[length] = '\0';
      if (strncmp(path, root, strlen(root)) == 0) size = status.st_size;
    }
  }
  errno = saved;
  return size;
}

// Whether writing `length` bytes at `offset` (-1 for the file's own position)
// must fail, with errno set.
static int refused(int fd, size_t length, off64_t offset) {
  const off64_t size = full_at(fd);
  if (size < 0 || length == 0) return 0;
  if (offset < 0) {
    const int flags = fcntl(fd, F_GETFL);
    offset = flags >= 0 && (flags & O_APPEND) ? size : lseek64(fd, 0, SEEK_CUR);
  }
  if (offset + (off64_t)length <= size) return 0;
  const char *mark = getenv("DISK_FULL_REFUSED");
  const int marked = mark == NULL ? -1 : openat(AT_FDCWD, mark, O_WRONLY | O_CREAT | O_CLOEXEC, 0600);
  if (marked >= 0) close(marked);
  errno = ENOSPC;
  return 1;
}

static size_t total(const struct iovec *parts, int count) {
  size_t length = 0;
  for (int i = 0; i < count; i++) length += parts[i].iov_len;
  return length;
}

ssize_t write(int fd, const void *bytes, size_t length) {
  return refused(fd, length, -1) ? -1 : REAL(write)(fd, bytes, length);
}
ssize_t pwrite(int fd, const void *bytes, size_t length, off_t offset) {
  return refused(fd, length, offset) ? -1 : REAL(pwrite)(fd, bytes, length, offset);
}
ssize_t pwrite64(int fd, const void *bytes, size_t length, off64_t offset) {
  return refused(fd, length, offset) ? -1 : REAL(pwrite64)(fd, bytes, length, offset);
}
ssize_t writev(int fd, const struct iovec *parts, int count) {
  return refused(fd, total(parts, count), -1) ? -1 : REAL(writev)(fd, parts, count);
}
ssize_t pwritev(int fd, const struct iovec *parts, int count, off_t offset) {
  return refused(fd, total(parts, count), offset) ? -1 : REAL(pwritev)(fd, parts, count, offset);
}
ssize_t pwritev64(int fd, const struct iovec *parts, int count, off64_t offset) {
  return refused(fd, total(parts, count), offset) ? -1 : REAL(pwritev64)(fd, parts, count, offset);
}
ssize_t copy_file_range(int in, off64_t *in_offset, int out, off64_t *out_offset, size_t length, unsigned int flags) {
  return refused(out, length, out_offset == NULL ? -1 : *out_offset)
             ? -1
             : REAL(copy_file_range)(in, in_offset, out, out_offset, length, flags);
}
ssize_t sendfile64(int out, int in, off64_t *offset, size_t length) {
  static ssize_t (*real)(int, int, off64_t *, size_t);
  if (real == NULL) real = real_symbol("sendfile64");
  return refused(out, length, -1) ? -1 : real(out, in, offset, length);
}
int fallocate(int fd, int mode, off_t offset, off_t length) {
  return refused(fd, length, offset) ? -1 : REAL(fallocate)(fd, mode, offset, length);
}
int fallocate64(int fd, int mode, off64_t offset, off64_t length) {
  return refused(fd, length, offset) ? -1 : REAL(fallocate64)(fd, mode, offset, length);
}
// These return the error instead of setting errno.
int posix_fallocate(int fd, off_t offset, off_t length) {
  return refused(fd, length, offset) ? ENOSPC : REAL(posix_fallocate)(fd, offset, length);
}
int posix_fallocate64(int fd, off64_t offset, off64_t length) {
  return refused(fd, length, offset) ? ENOSPC : REAL(posix_fallocate64)(fd, offset, length);
}
