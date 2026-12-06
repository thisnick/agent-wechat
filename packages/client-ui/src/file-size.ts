/** A file's size as the chat shows it: whole kilobytes below 1 MB, then megabytes with one decimal. */
export const fileSize = (bytes: number) => (bytes < 1024 * 1024 ? `${Math.ceil(bytes / 1024)} KB` : `${(bytes / 1024 / 1024).toFixed(1)} MB`);
