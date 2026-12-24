# **Complete file manager stress-testing & failure-testing checklist**

If you're building a file manager and want it to be practically indestructible, you need to test much more than whether files open, copy, move and delete.

You need to test **every operation under normal conditions, abnormal conditions, resource exhaustion, filesystem corruption, permission failures, concurrent access, crashes and unexpected user behaviour.**

The goal is to make sure:

- No operation silently corrupts data.
- No operation accidentally deletes or overwrites the wrong data.
- No crash leaves the filesystem in an inconsistent state.
- Every failure produces a recoverable outcome.
- The application survives hostile filenames, enormous directories and broken filesystems.
- Interrupted operations can be safely resumed or rolled back.

One important distinction: absolute indestructibility is impossible. The engineering target is graceful failure, data integrity and recoverability.

# **1. Path handling and navigation**

Test every combination of paths, including malformed and hostile paths.

- [x] Empty path: `""`
- [x] Single `/`
- [x] `.` and `./`
- [x] `..` and `../`
- [x] Multiple parent traversals: `../../../../`
- [x] Repeated separators: `////`
- [x] Mixed separators: `/foo\\bar`
- [x] Trailing slash on files.
- [x] Trailing slash on directories.
- [x] Absolute paths.
- [x] Relative paths.
- [x] Paths containing spaces.
- [x] Leading/trailing whitespace.
- [x] Tabs and newlines in paths.
- [x] Null bytes.
- [x] Invalid UTF-8 filenames.
- [x] Unicode filenames.
- [x] Emoji filenames.
- [x] Combining Unicode characters.
- [x] Visually identical but byte-different filenames.
- [x] Extremely long filenames.
- [x] Extremely long directory paths.
- [x] Reserved system names.
- [x] Names containing shell metacharacters.
- [x] Names beginning with `-`.
- [x] Names containing quotes.
- [x] Names containing brackets and braces.
- [x] Names containing semicolons.
- [x] Names containing `%`, `#`, `?`.
- [x] Hidden files (`.config`, `.local`).
- [x] Files with no extension.
- [x] Files with multiple extensions.
- [x] Case-sensitive name collisions.
- [ ] Case-insensitive name collisions.
- [x] Unicode normalization collisions.
- [x] Filename ending with a dot.
- [x] Filename consisting entirely of dots.
- [x] Path that points to a nonexistent location.
- [x] Path whose parent is a regular file.
- [x] Path that changes while being resolved.
- [x] Path containing symlink traversal.
- [x] Path escaping a restricted root.

**Expected:** No crashes, hangs, incorrect path resolution or accidental access outside the intended directory.

# **2. File creation**

- [x] Create a normal empty file.
- [x] Create a file containing one byte.
- [x] Create a very large file.
- [x] Create a file with a Unicode name.
- [x] Create a hidden file.
- [x] Create a file without an extension.
- [x] Create a file with an existing name.
- [x] Create a file with an existing directory name.
- [x] Create a file inside a nonexistent directory.
- [x] Create a file inside a read-only directory.
- [ ] Create a file on a full disk.
- [ ] Create a file after quota exhaustion.
- [ ] Create a file on a disconnected network mount.
- [ ] Create a file on a read-only filesystem.
- [x] Create a file with insufficient permissions.
- [x] Create a file while another process creates the same name.
- [x] Create a file while the parent directory is being deleted.
- [x] Create a file with an extremely long name.
- [ ] Create a file with a reserved name.
- [x] Create a file with a dangling symlink as its destination.
- [x] Create a file with a broken destination path.
- [ ] Create a file while the application is shutting down.

# **3. File reading**

- [x] Read an empty file.
- [x] Read a one-byte file.
- [ ] Read a massive file.
- [x] Read a binary file.
- [x] Read malformed text.
- [x] Read invalid UTF-8.
- [ ] Read an encrypted file.
- [ ] Read a corrupted file.
- [x] Read a sparse file.
- [ ] Read a file with unusual metadata.
- [x] Read a file without read permission.
- [x] Read a file with execute-only permissions.
- [x] Read a directory as a file.
- [x] Read a nonexistent file.
- [x] Read a deleted file.
- [x] Read a file while another process modifies it.
- [x] Read a file while another process truncates it.
- [x] Read a file while another process renames it.
- [x] Read a file while another process deletes it.
- [ ] Read a file on a disconnected network mount.
- [ ] Read a file with an I/O error midway.
- [x] Read a file with an unexpected EOF.
- [x] Read a file with a changing size.
- [x] Read a file with a misleading extension.
- [x] Read a file whose contents are maliciously crafted.

# **4. File writing and modification**

- [x] Write to an empty file.
- [x] Overwrite an existing file.
- [x] Append to an existing file.
- [x] Truncate a file.
- [x] Write zero bytes.
- [x] Write one byte.
- [ ] Write several gigabytes.
- [ ] Write until disk exhaustion.
- [ ] Write until quota exhaustion.
- [x] Write to a read-only file.
- [x] Write to a read-only directory.
- [ ] Write to a locked file.
- [x] Write to a deleted file handle.
- [x] Write while another process writes.
- [x] Write while another process reads.
- [x] Write while another process deletes.
- [x] Write while another process renames.
- [ ] Write to a file on a disconnected network share.
- [x] Write with insufficient permissions.
- [ ] Write to a full filesystem.
- [ ] Write to a filesystem remounted read-only.
- [ ] Write with interrupted I/O.
- [ ] Write with partial writes.
- [ ] Write with short writes.
- [ ] Write with delayed write failures.
- [ ] Write with failed `fsync`.
- [ ] Write with failed metadata synchronization.
- [ ] Write with a process crash mid-write.
- [ ] Write with a system crash mid-write.
- [ ] Write while the application loses its own access to the file.

**Critical assertion:** A failed write must not silently report success or leave corrupted contents while claiming the original operation completed.

# **5. Copy operations**

- [x] Copy a small file.
- [ ] Copy a huge file.
- [x] Copy an empty file.
- [x] Copy a hidden file.
- [x] Copy a binary file.
- [x] Copy a symbolic link.
- [x] Copy a hard link.
- [x] Copy a directory recursively.
- [x] Copy an empty directory.
- [x] Copy a directory with thousands of files.
- [ ] Copy a directory with millions of entries (scale testing).
- [x] Copy into itself.
- [x] Copy into a descendant directory.
- [x] Copy onto itself.
- [x] Copy onto an existing file.
- [x] Copy onto an existing directory.
- [x] Copy onto a read-only destination.
- [ ] Copy onto a full disk.
- [x] Copy across filesystems.
- [ ] Copy across different filesystem types.
- [ ] Copy between local and network storage.
- [x] Copy a file that changes during copying.
- [x] Copy a file deleted during copying.
- [x] Copy a file renamed during copying.
- [x] Copy when source permissions change.
- [x] Copy when destination permissions change.
- [x] Copy with insufficient source permissions.
- [x] Copy with insufficient destination permissions.
- [x] Copy with destination name collisions.
- [x] Copy when the destination disappears.
- [ ] Copy when the source mount disappears.
- [x] Interrupt copy manually.
- [ ] Kill the application during copy.
- [ ] Kill the process during copy.
- [ ] Simulate power loss during copy.
- [x] Retry a failed copy.
- [x] Retry an already completed copy.
- [x] Verify byte-for-byte integrity after copying.
- [x] Verify metadata preservation according to the promised policy.

# **6. Move and rename operations**

- [x] Rename a normal file.
- [x] Rename a directory.
- [x] Rename to an existing filename.
- [x] Rename to an existing directory name.
- [x] Rename to an empty name.
- [x] Rename to a very long name.
- [x] Rename to a hidden name.
- [x] Rename between different capitalization.
- [x] Rename between Unicode normalization variants.
- [x] Move a file into another directory.
- [x] Move a directory into another directory.
- [x] Move a directory into itself.
- [x] Move a directory into its descendant.
- [x] Move a file onto itself.
- [x] Move a file across filesystems.
- [ ] Move a file between mounted drives.
- [ ] Move onto a full destination filesystem.
- [ ] Move onto a read-only filesystem.
- [x] Move when source permissions are revoked.
- [x] Move when destination permissions are revoked.
- [x] Move an open file.
- [x] Move a file being read.
- [x] Move a file being written.
- [x] Move a file while another process moves it.
- [x] Move a file while another process deletes it.
- [x] Move a directory containing symlinks.
- [x] Move a directory containing broken symlinks.
- [x] Interrupt a cross-filesystem move.
- [ ] Crash after destination copy but before source deletion.
- [ ] Crash after source deletion but before operation confirmation.
- [ ] Retry a partially completed move.

# **7. Deletion and trash**

- [x] Delete an empty file.
- [x] Delete a large file.
- [x] Delete a hidden file.
- [x] Delete a read-only file.
- [x] Delete an open file.
- [x] Delete a file being written.
- [x] Delete a file being copied.
- [x] Delete a nonexistent file.
- [x] Delete a directory.
- [x] Delete a non-empty directory.
- [x] Delete a directory with thousands of entries.
- [x] Delete a directory containing unreadable entries.
- [x] Delete a directory containing symlinks.
- [x] Delete a directory containing broken symlinks.
- [ ] Delete a mounted filesystem's root.
- [x] Delete `/`.
- [x] Delete `..`.
- [ ] Delete a parent directory.
- [x] Delete a directory while another process creates files inside it.
- [x] Delete files with unusual names.
- [x] Delete files with insufficient permissions.
- [ ] Delete files on read-only storage.
- [ ] Delete files on disconnected storage.
- [ ] Delete while the application crashes.
- [ ] Interrupt recursive deletion.
- [x] Trash a file.
- [x] Trash a directory.
- [ ] Trash a file across mount boundaries.
- [ ] Restore a trashed file.
- [ ] Restore a trashed directory.
- [ ] Restore into an existing filename.
- [ ] Restore when original parent no longer exists.
- [ ] Restore when original parent is inaccessible.
- [ ] Empty trash.
- [ ] Empty trash when some entries cannot be deleted.
- [ ] Recover from a crash during trash operations.
- [ ] Handle trash metadata corruption.

# **8. Directory operations**

- [x] Create a directory.
- [x] Create nested directories.
- [x] Create an existing directory.
- [x] Create a directory where a file exists.
- [x] Create a directory without parent permissions.
- [x] Create directories recursively.
- [x] Create extremely deep directory trees.
- [x] List an empty directory.
- [ ] List a directory containing one million entries.
- [x] List an unreadable directory.
- [x] List a directory whose permissions change during listing.
- [x] List a directory while files are added.
- [x] List a directory while files are removed.
- [x] List a directory while it is renamed.
- [ ] List a directory on disconnected storage.
- [ ] List a directory with corrupted entries.
- [x] List a directory containing symlink loops.
- [x] Open a file as a directory.
- [ ] Open a directory as a file.
- [x] Navigate to a deleted directory.
- [ ] Navigate to a renamed directory.
- [ ] Navigate backwards after its parent is removed.
- [x] Navigate to an inaccessible directory.
- [ ] Navigate to a mount point.
- [ ] Navigate out of a mount point.
- [ ] Handle directory enumeration errors halfway through.

# **9. Symbolic links and hard links**

This is one of the most important areas for a Linux file manager.

- [ ] Open a valid symlink.
- [x] Open a dangling symlink.
- [x] Open a circular symlink.
- [x] Open a symlink pointing to itself.
- [x] Open a symlink chain.
- [x] Open a symlink chain exceeding the OS limit.
- [x] Navigate through a symlink to a directory.
- [x] Navigate through a symlink to a file.
- [ ] Navigate through a symlink pointing outside the current root.
- [x] Copy a symlink itself.
- [ ] Copy the symlink target.
- [x] Move a symlink.
- [x] Delete a symlink without deleting its target.
- [x] Rename a symlink.
- [x] Create an absolute symlink.
- [x] Create a relative symlink.
- [x] Create a broken symlink.
- [x] Create a symlink with an inaccessible target.
- [x] Replace a symlink target while browsing it.
- [x] Replace a directory with a symlink during traversal.
- [x] Create a hard link.
- [ ] Create a hard link across filesystems.
- [x] Create a hard link to a directory.
- [x] Delete one hard link while another exists.
- [x] Modify a file through one hard link and verify the other.
- [x] Display correct link counts.
- [x] Detect hard links to the same inode.
- [ ] Handle hard links with different displayed names.
- [x] Handle symlink loops during recursive operations.

# **10. Permissions and ownership**

- [x] No read permission.
- [x] No write permission.
- [x] No execute permission.
- [x] No directory listing permission.
- [x] No directory traversal permission.
- [x] Read-only file.
- [x] Write-only file.
- [x] Execute-only file.
- [x] Permission denied on parent directory.
- [x] Permission denied on destination directory.
- [x] Permission changed during operation.
- [ ] Ownership changed during operation.
- [ ] Root-owned files.
- [ ] Files owned by another user.
- [ ] Group-owned files.
- [ ] Unknown UID/GID.
- [ ] Missing user/group database entries.
- [x] Sticky-bit directories.
- [ ] Setuid files.
- [ ] Setgid files.
- [ ] Files with unusual permission combinations.
- [ ] ACL restrictions.
- [ ] ACL inheritance.
- [ ] Default ACLs.
- [ ] Immutable files.
- [ ] Append-only files.
- [ ] SELinux restrictions.
- [ ] AppArmor restrictions.
- [ ] Linux capabilities.
- [ ] Permission changes while the file is open.
- [ ] Ownership changes without privileges.
- [ ] Failed `chmod`.
- [ ] Failed `chown`.
- [ ] Failed ACL modification.
- [ ] Permission display when metadata cannot be read.

# **11. Storage and filesystem failures**

Test on actual filesystems, not just mocked file operations.

- [x] ext4.
- [ ] Btrfs.
- [ ] XFS.
- [ ] F2FS.
- [ ] FAT32.
- [ ] exFAT.
- [ ] NTFS.
- [x] tmpfs.
- [ ] OverlayFS.
- [ ] FUSE filesystems.
- [ ] NFS.
- [ ] SMB/CIFS.
- [ ] SSHFS.
- [ ] Removable USB storage.
- [ ] SD cards.
- [ ] External HDDs.
- [ ] External SSDs.
- [ ] Encrypted volumes.
- [x] Read-only mounts.
- [ ] Filesystems with case-insensitive names.
- [ ] Filesystems with restricted filename characters.
- [ ] Filesystems with different timestamp precision.

**Failure injection:**

- [x] Disk completely full.
- [ ] Inode exhaustion.
- [ ] User quota exhausted.
- [ ] Group quota exhausted.
- [x] Filesystem becomes read-only.
- [ ] Filesystem becomes unavailable.
- [ ] Device disconnects during reading.
- [ ] Device disconnects during writing.
- [ ] Device disconnects during copying.
- [ ] Device disconnects during moving.
- [ ] Device disconnects during deletion.
- [ ] I/O timeout.
- [ ] I/O error.
- [ ] Bad sectors.
- [ ] Corrupted filesystem metadata.
- [ ] Filesystem journal recovery.
- [ ] Mount becomes stale.
- [ ] Network connection drops.
- [ ] Network connection becomes extremely slow.
- [ ] Network connection repeatedly disconnects.
- [ ] Server becomes unavailable.
- [ ] Server returns permission errors.
- [ ] Server returns inconsistent metadata.
- [ ] Mount disappears and reappears.
- [ ] Same mount appears through multiple paths.

# **12. File metadata**

- [ ] Missing metadata.
- [ ] Invalid metadata.
- [ ] Corrupted metadata.
- [x] Negative or unusual timestamps.
- [x] Future modification timestamps.
- [x] Timestamp from 1970.
- [x] Timestamp near the 2038 boundary.
- [ ] Different timestamp precision.
- [ ] Time zone changes.
- [ ] Daylight-saving transitions.
- [ ] System clock changes during operation.
- [ ] Creation time unavailable.
- [ ] Modification time unavailable.
- [ ] Access time unavailable.
- [ ] Incorrect file size.
- [ ] Huge file sizes.
- [x] Sparse file sizes.
- [ ] Incorrect ownership metadata.
- [x] Unknown MIME type.
- [ ] Incorrect MIME detection.
- [x] Misleading extensions.
- [ ] Extended attributes.
- [ ] Extended attributes too large.
- [ ] Extended attributes inaccessible.
- [ ] SELinux labels.
- [ ] File capabilities.
- [ ] Alternate data streams where applicable.
- [x] Metadata preservation during copy.
- [x] Metadata preservation during move.
- [ ] Metadata preservation during backup and restore.

# **13. Archive handling**

If the file manager supports archive browsing and extraction, this deserves its own test suite.

- [x] Empty ZIP.
- [x] Empty TAR.
- [x] Empty archive.
- [x] Corrupted ZIP.
- [x] Corrupted TAR.
- [x] Truncated archive.
- [ ] Password-protected archive.
- [ ] Incorrect archive password.
- [x] Unsupported compression method.
- [x] Unsupported archive format.
- [ ] Extremely large archive.
- [ ] Archive containing millions of files.
- [x] Archive containing zero-byte files.
- [x] Archive containing duplicate filenames.
- [x] Archive containing Unicode filenames.
- [x] Archive containing invalid filenames.
- [x] Archive containing absolute paths.
- [x] Archive containing `../` traversal entries.
- [x] Archive containing symlinks.
- [x] Archive containing hard links.
- [x] Archive containing device nodes.
- [x] Archive containing FIFOs.
- [x] Archive containing nested archives.
- [ ] Archive containing encrypted entries.
- [x] Archive with incorrect checksums.
- [x] Archive with malformed headers.
- [x] Archive with decompression bombs.
- [ ] Archive with extreme compression ratios.
- [x] Archive with conflicting file/directory entries.
- [x] Extract onto an existing file.
- [x] Extract onto an existing directory.
- [ ] Extract to a full disk.
- [x] Extract without permissions.
- [ ] Interrupt extraction.
- [ ] Crash during extraction.
- [ ] Cancel extraction.
- [ ] Verify no partial extraction is reported as complete.

**Security-critical:** ZIP Slip, archive bombs and malicious symlink extraction must never escape the intended extraction directory.

# **14. Search functionality**

- [x] Search an empty directory.
- [ ] Search a directory with millions of entries.
- [x] Search a deeply nested directory.
- [x] Search hidden files.
- [x] Search hidden directories.
- [x] Search Unicode filenames.
- [x] Search case-insensitively.
- [ ] Search case-sensitively.
- [x] Search partial filenames.
- [x] Search exact filenames.
- [x] Search by extension.
- [ ] Search by file size.
- [ ] Search by modification date.
- [ ] Search by file type.
- [ ] Search by owner.
- [ ] Search by permissions.
- [x] Search with special regex characters.
- [x] Search with malformed regex.
- [x] Search while files are created.
- [x] Search while files are deleted.
- [x] Search while directories are renamed.
- [x] Search through symlinks.
- [x] Search through symlink loops.
- [x] Search inaccessible directories.
- [ ] Search disconnected drives.
- [ ] Search network mounts.
- [ ] Search with indexing disabled.
- [ ] Search with stale index data.
- [ ] Search with indexing interrupted.
- [x] Cancel a search.
- [x] Restart a cancelled search.
- [x] Search results contain duplicate paths.
- [x] Search results become invalid before opening.

# **15. File previews and thumbnails**

- [x] Preview empty files.
- [ ] Preview huge files.
- [ ] Preview malformed files.
- [ ] Preview corrupted images.
- [ ] Preview corrupted videos.
- [ ] Preview corrupted audio.
- [ ] Preview unsupported formats.
- [x] Preview files with misleading extensions.
- [ ] Preview files with incorrect MIME types.
- [ ] Preview images with extreme dimensions.
- [ ] Preview animated images with enormous frame counts.
- [ ] Preview videos with malformed metadata.
- [ ] Preview audio with malformed metadata.
- [ ] Preview PDF files with malformed structures.
- [ ] Preview PDFs with enormous page counts.
- [ ] Preview files with embedded malicious content.
- [ ] Preview files that disappear while rendering.
- [ ] Preview files that change while rendering.
- [ ] Thumbnail generation fails.
- [ ] Thumbnail cache becomes corrupted.
- [ ] Thumbnail cache becomes full.
- [ ] Thumbnail cache permissions denied.
- [ ] Thumbnail generator crashes.
- [ ] Thumbnail generation times out.
- [ ] Cancel thumbnail generation.
- [ ] Prevent thumbnail memory exhaustion.
- [ ] Prevent malicious image dimensions from exhausting memory.

# **16. Application crashes and recovery**

This is where you determine whether the file manager is actually robust.

- [ ] Crash while browsing.
- [ ] Crash while opening a file.
- [ ] Crash while copying.
- [ ] Crash while moving.
- [ ] Crash while deleting.
- [ ] Crash while extracting.
- [ ] Crash while searching.
- [ ] Crash while generating thumbnails.
- [ ] Crash while renaming.
- [ ] Crash while changing permissions.
- [ ] Crash while mounting a volume.
- [ ] Crash while unmounting a volume.
- [ ] Crash while emptying trash.
- [x] Crash while saving preferences.
- [x] Crash while updating bookmarks.
- [x] Crash while updating history.
- [x] Crash during multiple simultaneous operations.
- [ ] Force-kill the application.
- [ ] Send SIGTERM.
- [ ] Send SIGKILL.
- [ ] Trigger an out-of-memory kill.
- [ ] Simulate power failure.
- [x] Restart after an incomplete operation.
- [x] Restart after corrupted configuration.
- [ ] Restart after corrupted cache.
- [x] Restart after corrupted operation history.
- [x] Recover incomplete copy operations.
- [x] Recover incomplete move operations.
- [x] Recover incomplete deletion operations.
- [x] Detect orphaned temporary files.
- [x] Detect incomplete transactions.
- [ ] Recover from stale locks.
- [ ] Recover from interrupted mount operations.

**Expected:** The application must never claim an operation completed when it did not. It should identify incomplete operations and preserve recoverable data.

# **17. Concurrent operations and race conditions**

- [x] Copy the same file twice simultaneously.
- [x] Move the same file twice simultaneously.
- [x] Delete the same file twice simultaneously.
- [x] Rename the same file twice simultaneously.
- [ ] Write to the same file from multiple processes.
- [x] Read and write simultaneously.
- [x] Copy and delete simultaneously.
- [x] Move and delete simultaneously.
- [x] Rename and open simultaneously.
- [x] Create and delete the same directory simultaneously.
- [x] Modify permissions while copying.
- [ ] Change ownership while reading.
- [x] Modify a directory during recursive deletion.
- [x] Modify a directory during recursive copying.
- [x] Open a file while another process replaces it.
- [ ] Replace a file between permission check and open.
- [x] Replace a directory with a symlink during traversal.
- [x] Run two recursive operations on overlapping trees.
- [x] Run hundreds of simultaneous operations.
- [ ] Run multiple file manager windows on the same directory.
- [ ] Run multiple file manager instances.
- [ ] Run operations from the terminal simultaneously.
- [ ] Run operations from another graphical file manager simultaneously.

Test for TOCTOU vulnerabilities, deadlocks, lock starvation and inconsistent results.&#x20;

[image](https://www.google.com/s2/favicons?domain=https://danielcosenza.com\&sz=32)

Daniel Cosenza's Blog+2



# **18. Resource exhaustion and performance**

- [ ] RAM exhaustion.
- [ ] CPU saturation.
- [ ] Disk space exhaustion.
- [ ] Inode exhaustion.
- [ ] File descriptor exhaustion.
- [ ] Process limit exhaustion.
- [ ] Thread limit exhaustion.
- [x] Extremely large directory listings.
- [x] Extremely deep directory trees.
- [ ] Millions of tiny files.
- [ ] Thousands of huge files.
- [x] Hundreds of simultaneous copy jobs.
- [ ] Thousands of simultaneous thumbnail requests.
- [ ] Very slow storage.
- [ ] Very slow network storage.
- [ ] Storage with extremely high latency.
- [ ] Large thumbnail caches.
- [ ] Huge clipboard contents.
- [x] Huge search result sets.
- [ ] Huge selection sets.
- [x] Huge file operation queues.
- [ ] Memory leaks after repeated navigation.
- [ ] Memory leaks after repeated previews.
- [x] File descriptor leaks after repeated operations.
- [ ] Zombie subprocesses.
- [ ] Stuck worker threads.
- [ ] Unresponsive GUI under load.
- [ ] UI freezes during background operations.
- [ ] Excessive CPU use while idle.
- [ ] Excessive disk I/O while idle.
- [ ] Excessive network traffic while idle.

# **19. User interface and interaction failures**

A file manager can have a perfect backend and still be unusable.

- [ ] Double-click opens exactly once.
- [ ] Single-click selection works.
- [ ] Ctrl-click multi-selection works.
- [ ] Shift-click range selection works.
- [ ] Ctrl+A selects the correct entries.
- [x] Selection survives sorting.
- [ ] Selection survives refreshing.
- [ ] Selection updates after rename.
- [ ] Selection updates after deletion.
- [ ] Selection updates after external filesystem changes.
- [ ] Drag-and-drop into the same directory.
- [ ] Drag-and-drop into another directory.
- [ ] Drag-and-drop across filesystems.
- [ ] Drag-and-drop onto a file.
- [ ] Drag-and-drop onto a directory.
- [ ] Drag-and-drop onto an invalid target.
- [ ] Drag-and-drop while the target disappears.
- [ ] Drag-and-drop with mixed selections.
- [ ] Drag-and-drop with permission errors.
- [ ] Cut and paste.
- [ ] Copy and paste.
- [ ] Paste into an existing filename.
- [ ] Paste after source deletion.
- [ ] Paste after source rename.
- [ ] Paste after clipboard expiration.
- [ ] Clipboard contains invalid file references.
- [ ] Clipboard contains files from disconnected storage.
- [ ] Keyboard navigation.
- [ ] Keyboard shortcuts.
- [ ] Shortcut conflicts.
- [ ] Context menu on files.
- [ ] Context menu on directories.
- [ ] Context menu on empty space.
- [ ] Context menu on multiple selections.
- [ ] Context menu on inaccessible files.
- [ ] Right-click while selection changes.
- [ ] Middle-click behavior.
- [ ] Mouse wheel navigation.
- [ ] Touchpad gestures.
- [ ] Window resizing.
- [ ] Window minimization.
- [ ] Window maximization.
- [ ] Multiple windows.
- [ ] Multiple tabs.
- [ ] Split-pane synchronization.
- [ ] UI scaling.
- [ ] High-DPI screens.
- [ ] Fractional scaling.
- [ ] Screen resolution changes.
- [ ] Display disconnect during operation.
- [ ] Theme changes during runtime.
- [ ] Font changes during runtime.
- [ ] Extremely long filenames overflowing the UI.
- [ ] Extremely long paths overflowing the UI.
- [ ] Missing icons.
- [ ] Corrupted icon theme.
- [ ] Missing fonts.
- [ ] Right-to-left filenames.
- [ ] Text truncation and tooltip accuracy.

# **20. Desktop integration (Linux / Arch)**

Since the target is an Arch Linux desktop, test the actual desktop environment and system integration too.

- [ ] Launch from application menu.
- [ ] Launch from terminal.
- [x] Launch through a desktop entry.
- [ ] Launch through a file association.
- [ ] Launch multiple instances.
- [ ] Launch when another instance is already running.
- [x] Launch with an invalid working directory.
- [ ] Launch with missing environment variables.
- [x] Launch without a graphical session.
- [ ] Launch without a D-Bus session.
- [ ] Launch without a functioning D-Bus service.
- [ ] Launch without an XDG runtime directory.
- [ ] Launch with an invalid XDG configuration directory.
- [ ] Launch with an invalid home directory.
- [ ] Launch with a read-only home directory.
- [ ] Launch without an icon theme.
- [ ] Launch without a GTK/Qt theme, depending on toolkit.
- [ ] Test under Hyprland.
- [ ] Test under X11.
- [ ] Test under Wayland.
- [ ] Test with different compositors.
- [ ] Test with multiple monitors.
- [ ] Test with different clipboard managers.
- [ ] Test with portal services unavailable.
- [ ] Test with notification services unavailable.
- [ ] Test with file association services unavailable.
- [ ] Test with MIME databases missing.
- [ ] Test with thumbnail services missing.
- [ ] Test with GVfs unavailable, if supported.
- [ ] Test with UDisks unavailable, if supported.
- [ ] Test with polkit unavailable, if privileged actions are supported.
- [ ] Test with systemd user services unavailable.
- [ ] Test with desktop notifications disabled.
- [ ] Test with a broken default application association.
- [ ] Test with no default terminal emulator.
- [ ] Test with no default text editor.
- [ ] Test with no default image viewer.
- [ ] Test with no default archive manager.
- [ ] Test opening files through `xdg-open`.
- [ ] Test opening files through `gio open`, if applicable.
- [ ] Test launching external applications that immediately crash.
- [ ] Test launching external applications that take several minutes to respond.

# **21. External application and file association failures**

- [ ] Unknown file extension.
- [ ] No file extension.
- [ ] Incorrect MIME type.
- [ ] Multiple applications registered for the same type.
- [ ] No application registered.
- [ ] Default application removed.
- [ ] Default application executable missing.
- [ ] Default application permissions denied.
- [ ] Default application crashes.
- [ ] Default application hangs.
- [ ] Default application receives an invalid URI.
- [ ] Default application cannot access the selected file.
- [ ] File is deleted before application launch.
- [ ] File is renamed before application launch.
- [ ] Application opens the wrong file.
- [ ] Application receives multiple files incorrectly.
- [ ] Application fails to handle filenames with spaces.
- [ ] Application fails to handle Unicode filenames.
- [ ] Application receives a maliciously crafted filename.
- [ ] Executable file is accidentally launched instead of opened as text.
- [ ] Executable permission is absent.
- [ ] Desktop entry is malformed.
- [ ] Desktop entry uses an invalid executable path.

# **22. Security and malicious inputs**

This section is especially important if your file manager runs external programs, extracts archives, generates previews or supports elevated operations.

- [x] Path traversal.
- [x] Symlink escape.
- [x] TOCTOU attacks.
- [x] Malicious filenames.
- [x] Shell injection through filenames.
- [x] Command injection through file metadata.
- [x] Argument injection through filenames beginning with `-`.
- [ ] Malicious desktop entries.
- [ ] Malicious MIME associations.
- [x] Malicious archive contents.
- [x] ZIP Slip.
- [x] Archive decompression bombs.
- [x] Malicious symbolic links inside archives.
- [ ] Malformed image files.
- [ ] Malformed video files.
- [ ] Malformed PDF files.
- [ ] Malicious thumbnail generators.
- [ ] Malicious metadata.
- [x] Files with forged extensions.
- [ ] Files with spoofed MIME types.
- [ ] Files with embedded scripts.
- [ ] Files with embedded executables.
- [x] Files containing terminal escape sequences.
- [x] Filenames containing control characters.
- [x] Filenames containing bidirectional Unicode controls.
- [x] Filename spoofing using invisible characters.
- [x] Unicode homoglyph attacks.
- [ ] Malicious mount points.
- [ ] Bind-mount escape.
- [ ] FUSE filesystem returning malicious metadata.
- [ ] Untrusted network filesystem.
- [ ] Privilege escalation through helper processes.
- [ ] Accidental execution of untrusted files.
- [ ] Accidental modification of sensitive files.
- [x] Accidental traversal into protected system directories.
- [x] Unsafe recursive deletion.
- [ ] Unsafe temporary file creation.
- [ ] Temporary file name collisions.
- [x] Insecure permission defaults.
- [ ] Sensitive information exposed in logs.
- [ ] Passwords or credentials exposed in error dialogs.
- [ ] Race conditions involving privileged operations.

# **23. Mounting and removable devices**

- [ ] Mount a USB drive.
- [ ] Mount an external HDD.
- [ ] Mount an external SSD.
- [ ] Mount an SD card.
- [ ] Mount an encrypted volume.
- [ ] Mount a read-only volume.
- [ ] Mount an unsupported filesystem.
- [ ] Mount a corrupted filesystem.
- [ ] Mount a filesystem with no available space.
- [ ] Mount a filesystem without sufficient permissions.
- [ ] Mount a device with duplicate labels.
- [ ] Mount a device with duplicate UUIDs.
- [ ] Mount two devices with identical volume names.
- [ ] Mount the same device twice.
- [ ] Unmount an idle volume.
- [ ] Unmount a volume with open files.
- [ ] Unmount during copying.
- [ ] Unmount during writing.
- [ ] Unmount during deletion.
- [ ] Unmount a busy volume.
- [ ] Force-unmount a disconnected device.
- [ ] Device disconnects during unmount.
- [ ] Device disconnects during file browsing.
- [ ] Device disconnects while thumbnails are generated.
- [ ] Device reconnects with the same label.
- [ ] Device reconnects with a different mount point.
- [ ] Device reconnects with a different UUID.
- [ ] Mount operation times out.
- [ ] Unmount operation times out.
- [ ] Mount service crashes.
- [ ] Device disappears while the UI is displaying it.
- [ ] Volume reports incorrect free space.
- [ ] Volume has a corrupted filesystem label.

# **24. Configuration, preferences and persistence**

- [x] Configuration file missing.
- [x] Configuration file empty.
- [x] Configuration file corrupted.
- [x] Configuration file malformed.
- [x] Configuration file partially written.
- [x] Configuration file read-only.
- [ ] Configuration directory missing.
- [ ] Configuration directory inaccessible.
- [x] Invalid configuration values.
- [x] Unknown configuration keys.
- [ ] Old configuration version.
- [ ] Configuration migration failure.
- [x] Invalid theme configuration.
- [ ] Invalid icon theme.
- [ ] Invalid font settings.
- [x] Invalid sorting preferences.
- [ ] Invalid view preferences.
- [ ] Invalid bookmark entries.
- [ ] Invalid history entries.
- [x] Duplicate bookmarks.
- [x] Bookmarks pointing to deleted locations.
- [x] Bookmarks pointing to inaccessible locations.
- [ ] Bookmarks pointing to disconnected drives.
- [ ] Configuration changes while the application is running.
- [ ] Configuration overwritten by another instance.
- [ ] Application crashes while saving configuration.
- [ ] Disk becomes full while saving configuration.
- [x] Restore defaults.
- [x] Restart and verify persistence.
- [ ] Upgrade application and verify compatibility.
- [ ] Downgrade application and verify graceful handling.

# **25. Bookmarks, history and navigation state**

- [x] Add a bookmark.
- [x] Remove a bookmark.
- [x] Rename a bookmark.
- [x] Duplicate a bookmark.
- [x] Bookmark a nonexistent location.
- [x] Bookmark an inaccessible location.
- [ ] Bookmark a network location.
- [ ] Bookmark a removable drive.
- [x] Open a deleted bookmark.
- [ ] Navigate backward.
- [ ] Navigate forward.
- [ ] Navigate backward after a rename.
- [ ] Navigate forward after deletion.
- [ ] Navigate through a symlink.
- [x] Restore navigation after restart.
- [x] Restore tabs after restart.
- [x] Restore split-pane state after restart.
- [x] Restore selection after restart.
- [ ] Handle invalid history entries.
- [x] Handle extremely large history.
- [x] Clear history.
- [x] History database becomes corrupted.
- [ ] History database becomes read-only.

# **26. Sorting, filtering and display**

- [x] Sort alphabetically.
- [x] Sort reverse alphabetically.
- [x] Sort by size.
- [x] Sort by modification date.
- [ ] Sort by access date.
- [x] Sort by file type.
- [ ] Sort by permissions.
- [ ] Sort by owner.
- [x] Sort with missing metadata.
- [ ] Sort with invalid timestamps.
- [x] Sort with identical timestamps.
- [x] Sort with identical filenames.
- [ ] Sort numeric filenames naturally.
- [x] Sort Unicode filenames.
- [ ] Sort case-sensitive filenames.
- [x] Sort case-insensitive filenames.
- [x] Filter hidden files.
- [x] Filter by extension.
- [x] Filter by type.
- [x] Filter by name.
- [x] Filter with special characters.
- [x] Filter with invalid regex.
- [ ] Change sorting while listing.
- [ ] Change filtering during search.
- [ ] Refresh during sorting.
- [x] Verify stable sorting when entries have equal values.

# **27. Accessibility and usability**

- [ ] Complete keyboard-only navigation.
- [ ] Screen reader compatibility.
- [ ] Correct accessibility labels.
- [ ] Correct focus order.
- [ ] Visible keyboard focus.
- [ ] High-contrast themes.
- [ ] Font scaling.
- [ ] UI scaling.
- [ ] Color-independent status indicators.
- [ ] Error messages understandable without icons.
- [ ] Progress information accessible.
- [ ] Keyboard-accessible confirmation dialogs.
- [ ] Keyboard-accessible context menus.
- [ ] No keyboard traps.
- [ ] Correct focus restoration after closing dialogs.
- [ ] Correct focus restoration after file operations.
- [ ] Long filenames remain identifiable.
- [ ] Selection state is accessible.
- [ ] Operation cancellation is accessible.

# **28. Error messages and failure reporting**

Every failed operation needs to be tested for the accuracy of its error reporting.

- [x] `ENOENT` — No such file or directory.
- [x] `EACCES` — Permission denied.
- [x] `EPERM` — Operation not permitted.
- [x] `EEXIST` — File already exists.
- [x] `ENOTDIR` — Not a directory.
- [x] `EISDIR` — Is a directory.
- [x] `ENOTEMPTY` — Directory not empty.
- [x] `EXDEV` — Cross-device operation.
- [x] `ENOSPC` — No space left on device.
- [x] `EDQUOT` — Quota exceeded.
- [x] `EMFILE` — Too many open files.
- [x] `ENFILE` — System file table exhausted.
- [x] `EFBIG` — File too large.
- [x] `EINVAL` — Invalid argument.
- [x] `ELOOP` — Too many symbolic links.
- [x] `ENAMETOOLONG` — Filename too long.
- [x] `EROFS` — Read-only filesystem.
- [x] `EBUSY` — Device or resource busy.
- [x] `EIO` — Input/output error.
- [x] `ETIMEDOUT` — Operation timed out.
- [x] `ECONNRESET` — Connection reset.
- [x] `ENOTCONN` — Not connected.
- [x] `EPIPE` — Broken pipe.
- [x] `EINTR` — Interrupted system call.
- [x] `ENOMEM` — Out of memory.
- [x] `EAGAIN` — Resource temporarily unavailable.
- [x] `ESTALE` — Stale file handle.
- [x] `ENODEV` — No such device.
- [x] `ENXIO` — No such device or address.
- [x] `EOPNOTSUPP` — Operation not supported.
- [x] `ENOSYS` — Function not implemented.
- [x] `ECANCELED` — Operation cancelled.

For every error, verify:

1. No crash.
2. No silent failure.
3. No false success notification.
4. No unintended data modification.
5. No leaked resources.
6. The correct file/path is identified.
7. The user receives an understandable explanation.
8. A retry is possible when appropriate.
9. Partial completion is explicitly reported.
10. The application remains usable.

Linux errno references and filesystem behavior are documented in the [Linux open(2) manual](https://man7.org/linux/man-pages/man2/open.2.html?utm_source=chatgpt.com) and [rename(2) manual](https://man7.org/linux/man-pages/man2/rename.2.html?utm_source=chatgpt.com).

# **29. Data integrity verification**

This is arguably the most important test category.

After every operation, verify the actual filesystem state rather than trusting the UI.

- [x] File contents match original SHA-256 hash after copy.
- [x] File contents match after move.
- [x] File contents match after rename.
- [ ] File contents match after interrupted operations.
- [x] File size matches expected size.
- [x] No unexpected truncation.
- [x] No unexpected extension changes.
- [x] No duplicate files created accidentally.
- [x] No source files disappear unexpectedly.
- [ ] No destination files get overwritten unexpectedly.
- [x] No orphaned temporary files.
- [ ] No orphaned directories.
- [ ] No corrupted symlinks.
- [ ] No broken hard-link relationships where preservation was promised.
- [ ] No metadata corruption.
- [x] No unexpected permission changes.
- [ ] No unexpected ownership changes.
- [ ] No unexpected timestamp changes.
- [ ] No unexpected extended attribute changes.
- [ ] No data loss after application restart.
- [ ] No data loss after system restart.
- [ ] No data loss after simulated power failure.
- [x] No inconsistent directory listings.
- [x] No false operation history.
- [x] Undo restores the exact previous state.
- [x] Redo restores the exact subsequent state.
- [x] Repeated undo/redo does not corrupt data.

# **30. Operation queue and progress management**

- [x] Queue one operation.
- [x] Queue hundreds of operations.
- [x] Queue multiple operations on the same file.
- [x] Queue operations with dependent paths.
- [x] Queue operations with conflicting destinations.
- [x] Cancel queued operations.
- [x] Cancel currently running operations.
- [x] Pause operations.
- [x] Resume operations.
- [x] Retry failed operations.
- [x] Retry operations that partially succeeded.
- [x] Change operation priority.
- [ ] Close the operation window.
- [ ] Close the main application during operations.
- [x] Restart with pending operations.
- [x] Remove a queued operation.
- [x] Destination disappears while queued.
- [x] Source disappears while queued.
- [x] Permissions change while queued.
- [ ] Disk fills while queued.
- [ ] Network disconnects while queued.
- [ ] Progress reaches 100% before finalization.
- [x] Progress calculation for many tiny files.
- [ ] Progress calculation for one enormous file.
- [ ] Unknown file sizes.
- [ ] Incorrect estimated completion time.
- [ ] Progress reporting during retries.
- [x] Multiple simultaneous progress indicators.
- [x] Operation queue database corruption.

# **31. Installation, upgrades and lifecycle**

- [ ] Fresh installation.
- [ ] Installation without dependencies.
- [ ] Installation with conflicting dependencies.
- [ ] Missing runtime libraries.
- [ ] Missing shared libraries.
- [ ] Missing configuration directories.
- [ ] Missing cache directories.
- [ ] Missing icons.
- [ ] Missing translations.
- [ ] Application launched before installation finishes.
- [ ] Upgrade from previous version.
- [ ] Downgrade.
- [ ] Partial package upgrade.
- [ ] Interrupted installation.
- [ ] Interrupted upgrade.
- [ ] Application removed while running.
- [ ] Configuration survives upgrade.
- [ ] User data survives upgrade.
- [ ] Uninstallation preserves user files.
- [x] Reinstallation restores usable defaults.
- [ ] Application works after a kernel update.
- [ ] Application works after a library update.
- [ ] Application works after a desktop environment update.

# **32. Internationalization**

- [x] English locale.
- [x] Indian English locale.
- [x] Other language locales.
- [x] Non-Latin filenames.
- [x] Mixed-language filenames.
- [x] Arabic filenames.
- [x] Hebrew filenames.
- [x] Chinese filenames.
- [x] Japanese filenames.
- [x] Korean filenames.
- [x] Emoji filenames.
- [ ] Right-to-left interface.
- [x] Right-to-left text mixed with left-to-right text.
- [ ] Localized date formats.
- [ ] Localized number formats.
- [ ] Localized file sizes.
- [x] Missing translation strings.
- [ ] Incorrect translation strings.
- [ ] Long translated strings.
- [ ] Locale changes while application is running.
- [x] Unicode normalization consistency.

# **33. Testing the test suite itself**

You also need to test whether your testing system can actually detect failures.

- [x] Inject an artificial `ENOENT`.
- [x] Inject an artificial `EACCES`.
- [x] Inject an artificial `ENOSPC`.
- [x] Inject an artificial `EIO`.
- [ ] Inject random I/O failures.
- [ ] Inject delayed responses.
- [ ] Inject partial writes.
- [ ] Inject partial reads.
- [ ] Inject process termination.
- [ ] Inject random application crashes.
- [ ] Inject network interruptions.
- [ ] Inject filesystem unavailability.
- [ ] Inject corrupted metadata.
- [x] Inject concurrent filesystem modifications.
- [ ] Inject memory pressure.
- [ ] Inject file descriptor exhaustion.
- [ ] Run operations repeatedly for hours.
- [ ] Run operations overnight.
- [x] Run randomized sequences of operations.
- [x] Compare actual filesystem state against an independent reference model.
- [x] Verify every failure has an automated regression test.
- [ ] Verify tests are deterministic and do not pass merely because a race failed to occur.

Useful testing approaches include:

- [x] Property-based testing.
- [x] Fuzz testing.
- [x] Fault injection.
- [x] Filesystem stress testing.
- [x] Differential testing.
- [x] Model-based testing.
- [x] Crash-consistency testing.
- [x] Race detection.
- [ ] Memory sanitizers.

References: [Filesystem backend conformance testing](https://dk26.github.io/anyfs-design-manual/implementation/plan.html?utm_source=chatgpt.com) · [Filesystem safety and failure-handling guidelines](https://github.com/jlevy/tbd/blob/main/packages/tbd/docs/guidelines/filesystem-rules.md?utm_source=chatgpt.com) · [Research on filesystem bug classes](https://cs.uwaterloo.ca/~m285xu/assets/publication/hydra_ext-paper.pdf?utm_source=chatgpt.com#page=4).

# **34. Absolute acceptance criteria**

I would use these as release-blocking requirements.

| Requirement                 | Acceptable result                            |
| --------------------------- | -------------------------------------------- |
| Data corruption             | Zero                                         |
| Accidental data loss        | Zero                                         |
| Path traversal              | Zero successful unauthorized escapes         |
| Unhandled exceptions        | Zero                                         |
| Deadlocks                   | Zero                                         |
| Infinite loops              | Zero                                         |
| Silent failures             | Zero                                         |
| False success notifications | Zero                                         |
| Resource leaks              | Zero persistent leaks                        |
| Incorrect file operations   | Zero                                         |
| Recoverability              | All supported interrupted operations handled |
| Permission bypass           | Zero                                         |
| UI freezes                  | No indefinite freezes                        |
| Error reporting             | Every failure identifiable                   |
| Metadata integrity          | Matches documented guarantees                |

These are engineering targets, not claims that a finite test suite can mathematically prove zero defects.

# **35. How I'd actually execute this**

Don't just manually click through 1,000 scenarios. Build a test infrastructure.

**Recommended testing stack for a Linux file manager**

| Tool                           | Purpose                     |
| ------------------------------ | --------------------------- |
| `pytest` / Rust test framework | Automated tests             |
| `proptest` / Hypothesis        | Property-based testing      |
| `AFL++` / libFuzzer            | Fuzzing                     |
| `strace`                       | System-call inspection      |
| `valgrind`                     | Memory errors and leaks     |
| AddressSanitizer               | Memory safety               |
| ThreadSanitizer                | Race conditions             |
| `stress-ng`                    | Resource exhaustion         |
| `fio`                          | Storage stress              |
| `fsstress`                     | Filesystem operation stress |
| `bats`                         | Shell integration tests     |
| `sha256sum`                    | Data integrity verification |
| `inotifywait`                  | Filesystem event testing    |
| `losetup`                      | Isolated virtual disks      |
| `dm-flakey`                    | Simulated storage failures  |
| `systemd-run`                  | Process/resource isolation  |

Use disposable virtual disks and isolated test directories. Never run destructive tests against your actual home directory or production filesystem.

## **My recommended test hierarchy**

1. **Level 1 — Functional correctness**

   All basic operations, paths, directories, metadata and permissions.
2. **Level 2 — Edge cases**

   Weird filenames, symlinks, special files, empty files and unusual filesystem behavior.
3. **Level 3 — Failure injection**

   Disk full, device disconnects, I/O errors, permission changes and interrupted operations.
4. **Level 4 — Concurrency**

   Race conditions, simultaneous operations, external modifications and deadlocks.
5. **Level 5 — Security**

   Path traversal, malicious archives, command injection, symlink attacks and privilege boundaries.
6. **Level 6 — Stress and endurance**

   Millions of files, enormous files, resource exhaustion and extended runtime.
7. **Level 7 — Crash consistency**

   Kill the process at different stages of every mutating operation and verify the resulting filesystem.
8. **Level 8 — Real-world compatibility**

   Different filesystems, desktop environments, storage devices and Linux configurations.

**One final engineering recommendation:** Make every mutating operation pass this invariant:

`If an operation fails, the filesystem must either remain in its previous valid state or be left in an explicitly reported, recoverable state.`

And make every operation test verify three things independently:

1. What the application reported.
2. What actually happened to the filesystem.
3. Whether the original data can still be recovered.

That distinction is what separates a file manager that merely works from one engineered for reliability.
