# Argus Linux

Argus is a desktop process and performance monitor for Linux. Follow a process and its children, compare load across logical CPUs, or inspect each GPU on a hybrid laptop. The Linux port adapts the Rust and GPUI interface from [Argus for Windows](https://github.com/Ray-lea/Argus) and reads system metrics from `/proc` and `/sys`.

The app is available in **[14 interface languages](#interface-languages)**, including English and Spanish.

**Preview · 0.1.0-alpha.1 · Installer revision 2 · Linux x86-64**

[Download the preview](https://github.com/NullWandererr/argus-linux/releases/tag/linux-0.1.0-alpha.1-r2) · [Installation](../packaging/linux/README.md) · [Tested hardware](#tested-hardware) · [Contributing](CONTRIBUTING.md)

![Argus Linux Processes tab showing five resource charts, a process list and the This PC panel](preview-linux/processes-en.png)

## What you can inspect

- **Processes.** Search for an application, expand its process tree and track CPU and memory use for the group or a single process.
- **Performance.** Switch between total CPU usage and a separate chart for each logical CPU. Inspect memory allocation, disk reads and writes, or traffic on an individual network interface.
- **GPUs.** Select an adapter to see its activity. Additional readings such as dedicated memory, temperature and clock speed depend on the driver.
- **History, services and startup.** Review earlier samples, inspect systemd services and manage the applications that start with your session.

<details>
<summary>Performance screenshots: CPU and GPU</summary>

![CPU view with 24 logical processors on a Ryzen 9 5900X](preview-linux/cpu.png)

![GPU view showing memory use, temperature and clock speed on a GeForce RTX 3080](preview-linux/gpu.png)

</details>

## Interface languages

Arabic, Brazilian Portuguese, English, French, German, Hebrew, Japanese, Korean, Russian, Simplified Chinese, Spanish, Traditional Chinese, Turkish, and Ukrainian.

Argus initially follows your session language. To choose another, open **Settings → Language and appearance → Display language**. The change takes effect immediately.

## Install on Debian or Bazzite

Download the `.run` installer and its `.run.sha256` file from the [preview release](https://github.com/NullWandererr/argus-linux/releases/tag/linux-0.1.0-alpha.1-r2). Open a terminal in the download directory and run:

```sh
sha256sum -c Argus-Linux-0.1.0-alpha.1-f328aa54-r2-debian-bazzite-x86_64.run.sha256 &&
  sh ./Argus-Linux-0.1.0-alpha.1-f328aa54-r2-debian-bazzite-x86_64.run
```

The installer requires Python 3 and adds Argus to your application menu for the current user. The [installation guide](../packaging/linux/README.md) also covers updates.

## Tested hardware

The application in installer revision 2 is unchanged from [`f328aa54`](https://github.com/NullWandererr/argus-linux/commit/f328aa54d87dde5d918be47f58bfa287e756f34b).

| Environment | Verified in this preview |
| --- | --- |
| Debian 13.8 · KDE · GTX 1060 | Installation, updates and six UI test runs. The X11 window also opened and responded to a tab change with OpenGL when Vulkan was unavailable in an isolated test. |
| Bazzite 45 · KDE · RTX 3080 | The same installer, six UI test runs and a native Wayland launch. |
| Hybrid laptop · Radeon 780M and RTX 5060 Laptop | Both GPU charts responded to separate workloads in X11. After the laptop’s suspend settings were adjusted, both charts also updated in the same KDE Wayland window after two suspend/resume cycles. |

**Memory.** Across four comparable launches of the Processes view on Debian with fresh profiles, average proportional set size (PSS) fell from 264.5 to 219.6 MiB after changes to logo rendering and Vulkan initialization. Longer-running desktop sessions are tracked separately.

## Report a bug or contribute

[Report a bug or incorrect reading](https://github.com/NullWandererr/argus-linux/issues/new/choose) in English. Include the Argus revision, distribution, the steps you took and what you saw. For a code change, see [Contributing](CONTRIBUTING.md) for build instructions and the checks to run.

## Credits and license

Argus was created by **Ray-lea and the Argus contributors**. **NullWandererr** maintains this Linux port. The upstream history is included here, and the [upstream English README](../readme/README.en.md) documents the Windows edition. [AGPL-3.0-or-later license](../LICENSE) · [Third-party notices](../THIRD-PARTY-NOTICES.txt).
