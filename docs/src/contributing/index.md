# How to contribute

The most useful contribution is a device glint does not know yet.

| You want to | You need | Guide |
|---|---|---|
| Add a device with a known protocol | One data file, no code | [Add a device](add-a-device.md) |
| Add a new protocol | One driver directory | [Add a protocol](add-a-protocol.md) |
| Show that a driver sends the right bytes | One recording | [Record traffic](recordings.md) |

## Before you open a pull request

```console
$ cargo fmt --all --check
$ cargo clippy --workspace --all-targets -- -D warnings
$ cargo test --workspace
```

The tests need no hardware and open no device.

## How pull requests are reviewed

| Kind | What is checked |
|---|---|
| Device: only data files and recordings | CI passes, the IDs match your machine, the evidence matches `verification`. No code review |
| Protocol: one driver directory | The shared suite passes, every claim about the protocol has a source, the way back and permanent writes are looked at closely |
| Shared code | As usual, with extra care for everything under [Safety](../guide/safety.md) |

## Rules

- **Never send unknown commands to a device to see what happens.** Some controllers do not recover.
- Do not weaken a safety limit. A device that seems to need it is worth an issue first.
- Say where every number comes from: a project with file and commit, a recording or a link.
- Remove serial numbers from everything you share.
- Keep comments short, and pull requests to one subject.

## Work on these pages

The site is built with [mdBook](https://rust-lang.github.io/mdBook/) 0.5.4:

```console
$ cargo install mdbook --version 0.5.4 --locked
$ cargo run -p glint-docs-gen
$ mdbook serve docs
```

The second command writes the [supported hardware](../hardware.md) page from the data files. It is not
part of the repository, so run it before the first build and after a change in `devices/`.

Before a pull request, look for broken links and includes:

```console
$ mdbook build docs
$ cargo run -p glint-docs-gen -- check docs/book
```

## License

glint is GPL-3.0-or-later, and so is every contribution. Ported code names its source and license in
the first lines of the file. The source must be compatible with the GPL-3.0.
