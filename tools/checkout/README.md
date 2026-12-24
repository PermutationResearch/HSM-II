# checkout

Private copies of a folder for agents to work in, with a merge back. It does
the five things we used `ovnfs` for.

    checkout new . --name fix-dates    open a copy in ~/agent-checkouts/fix-dates
    checkout diff fix-dates --patch    see what was changed in it
    checkout apply fix-dates           merge that into the folder
    checkout ls
    checkout rm fix-dates

    blood build -o checkout

## How it works

- **Copies share storage.** Files are cloned with macOS `clonefile`, so a copy
  uses new space only for what is changed in it. There is no background service
  and no network mount. The folder and the checkouts must be on one APFS disk.
  On Linux the files are copied, so a checkout takes as much space as the folder.
- **You get the files as they are**, with edits not yet committed, and package
  folders such as `node_modules`. Other ignored files stay behind unless you ask
  for them: `--with target`.
- **Secrets stay behind**: `.env` files, keys and the rest of `SECRETS` in
  `open.blood`, even if Git tracks them.
- **Changes are counted with Git**, in a store kept outside the checkout. An
  agent confined to its checkout cannot change where `apply` writes, or have
  its own Git settings run.
- **`apply` is a three-way merge** against the folder as it is at that moment.
  If anything conflicts, nothing is written to the folder. The conflict markers
  go in the checkout, to be resolved there before `apply` runs again.
- `apply` needs Git 2.50 or newer. Older versions follow renames in this merge
  and cannot be told not to.
- `apply` never carries package folders, ignored files, or `.beads`.

## Not carried over from ovnfs

Snapshots and `fork`, checkouts on other machines, sharing with a microVM, and
Windows. A repository inside the folder is left out and named when you open the
checkout.

`rm` deletes for good, so it asks for `--force` if changes were not applied.

## Speed

On this repository (13,014 files and 14 package folders), one run each: `new`
8.1 s, `diff` 0.2 s, `apply --dry-run` 0.4 s, `rm` 11 s. `ovnfs new` took 1.7 s,
since it copies nothing until a file is read.

## Tests

    blood build -o checkout && node --test cli.test.mjs
