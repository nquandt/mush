# The mailbox (optional)

The mailbox helps two machines that are never online at the same time. For example, a laptop
that you open only in the evening, and a machine that is on only in the day. Without a mailbox,
a statement goes from one to the other only through a third machine that is online at both times.

The mailbox is a bucket with an S3 API: Cloudflare R2, AWS S3, Backblaze B2, MinIO or RustFS.

## What the provider sees

- Each statement is one object. Its name is random, and its content is encrypted with a key
  from the meeting key of the mesh.
- The provider sees the number of objects, their sizes and their times. It cannot read them.
- A removed machine does not get the next meeting key. It cannot read the objects that come
  after its removal. If it still has the keys of the bucket, it can delete objects. Change the
  keys of the bucket after you remove a machine.

## Set it up

1. Make a bucket, for example `mush`, and an access key that can read, list and write only that bucket.
2. Give the URL of the bucket to the mesh. Use the path style, and add the region if it is not `auto`:

   ```
   mush set mailbox "https://<account>.r2.cloudflarestorage.com/mush"
   ```

3. On each machine that must use the mailbox, write the file `mailbox.key` in the folder of the
   daemon, with `<access key id> <secret>`. Let only the daemon read the file:
   - Linux: `/var/lib/mush/mailbox.key`, mode 0600.
   - Windows: `C:\ProgramData\mush\mailbox.key`.

The keys of the bucket are not in the roster, because each member keeps the roster forever.

## How it works

- Each 30 minutes, and some seconds after the roster changes, the daemon lists the objects.
  It writes each statement that the bucket does not have.
- Only a machine with no connection to a member reads the objects. The other machines get the
  same statements with sync.
- On R2, a list is a paid operation. 100 machines make about 150,000 lists in a month.

To stop the mailbox, run `mush set mailbox ""`. The objects stay: delete the bucket if you do not need them.
