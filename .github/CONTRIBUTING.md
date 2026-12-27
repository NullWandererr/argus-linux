# Contributing to Argus Linux

**English** · [Español](CONTRIBUTING.es.md)

Bug reports, translation fixes and pull requests are welcome in English or Spanish. Start with the [installation guide](../packaging/linux/README.md) and [tested hardware](README.md#tested-hardware) to see which environments have been checked.

## Report a problem

[Choose an issue form](https://github.com/NullWandererr/argus-linux/issues/new/choose) and describe one problem per report. Include the Argus revision, your distribution, desktop environment, Wayland or X11 session, and the steps to reproduce it. Explain what you expected and what happened.

For example, if a GPU chart stops updating after resume, tell us which adapter was selected, whether its numeric reading stopped too, and whether the other charts kept moving. A screenshot cropped to the affected chart is usually enough. For security concerns, use the [private reporting instructions](SECURITY.md).

## Submit a change

Create a branch from `main` and keep each pull request focused on one change. Describe the effect on someone using Argus, how you tested it, and any hardware you still need help checking. Include a cropped screenshot for UI changes. For performance work, compare both revisions on the same machine and tab over the same interval. Identify the memory metric, such as RSS or PSS.

Use the project's commit format, for example `fix(linux): restore GPU chart after resume`. If you used AI assistance, name the model and describe what you verified yourself. If a change affects permissions, preferences or history formats, explain what happens when someone updates.

### Build and test locally

Install Rust, a C/C++ toolchain, and development packages for Fontconfig, FreeType, Wayland, X11 and XKB. From the repository root:

```sh
cargo build --locked -p argus --bin argus
cargo test --locked -p argus-core --test linux_snapshot
```

Run `target/debug/argus` in a graphical session to open your build. The [Linux UI probes](../tools/linux-probe/) exercise controls and devices in a virtual desktop. Contributions are distributed under the [project license](../LICENSE).
