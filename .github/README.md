# Argus Linux

Argus is a desktop process and performance monitor for Linux. Follow a process and its children, compare load across logical CPUs, or inspect each GPU on a hybrid laptop. The Linux port adapts the Rust and GPUI interface from [Argus for Windows](https://github.com/Ray-lea/Argus) and reads system metrics from `/proc` and `/sys`.

The app is available in **[14 interface languages](#interface-languages)**, including English and Spanish.

**Argus Linux 0.1.0-alpha.1 · Revision 6 preview · Linux x86-64**

[Download Argus Linux](https://github.com/NullWandererr/argus-linux/releases/latest) · [Installation](../packaging/linux/README.md) · [Tested hardware](#tested-hardware) · [Contributing](CONTRIBUTING.md)

Open **About → Check for updates** to check for a newer Linux revision. If your copy predates this button, follow the [one-time update instructions](../packaging/linux/README.md#update).

![Argus Linux Processes tab showing five resource charts, a process list and the This PC panel](preview-linux/processes-en.png)

## What you can inspect

- **Processes.** Search for an application, expand its process tree and track CPU and memory use for the group or a single process.
- **Performance.** Switch between total CPU usage and a separate chart for each logical CPU. Inspect memory allocation, disk reads and writes, or traffic on an individual network interface.
- **GPUs.** Select an adapter to see its activity. On Intel GPUs using the i915 driver, the graph can show activity from processes your account can see. On supported Intel GPUs using the xe driver, Argus estimates activity from time spent outside deep idle. Hover over the chart label for details. A dash means Argus has no reading. Additional readings such as dedicated memory, temperature and clock speed depend on the driver.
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

For the portable **AppImage**, download it from the [latest release](https://github.com/NullWandererr/argus-linux/releases/latest), make it executable and open it. See [portable use, KDE shortcuts and updates](../packaging/linux/README.md#portable-appimage).

For a menu installation, download the `.run` installer and its `.run.sha256` file from the [release page](https://github.com/NullWandererr/argus-linux/releases/latest). Open a terminal in the download directory and run:

```sh
sha256sum -c Argus-Linux-0.1.0-alpha.1-r6-x86_64.run.sha256 &&
  sh ./Argus-Linux-0.1.0-alpha.1-r6-x86_64.run
```

The installer requires Python 3 and adds Argus to your application menu for the current user. The [installation guide](../packaging/linux/README.md) also covers updates.

## Tested hardware

Argus Linux is available for x86-64. The same installer works on Debian 13.8 and Bazzite 45 with KDE Plasma.

| Graphics hardware | Available in Argus |
| --- | --- |
| Intel Arc B390 on Fedora KDE Wayland | The xe activity estimate responded to load and returned to baseline on a dimmed desktop. |
| Intel HD Graphics 530 on Debian | The i915 activity chart tracks GPU work by processes visible to your account. |
| GeForce GTX 1060 on Debian | The X11 interface can use OpenGL when Vulkan is unavailable. |
| GeForce RTX 3080 on Bazzite | GPU monitoring in a native KDE Wayland session. |
| Radeon 780M and GeForce RTX 5060 Laptop | Select either adapter to see its own activity chart in X11 or KDE Wayland. |

## Report a bug or contribute

[Report a bug or incorrect reading](https://github.com/NullWandererr/argus-linux/issues/new/choose) in English. Include the Argus revision, distribution, the steps you took and what you saw. For a code change, see [Contributing](CONTRIBUTING.md) for build instructions and the checks to run.

## Credits and license

Argus was created by **Ray-lea and the Argus contributors**. [NullWanderer](https://github.com/NullWandererr) maintains this Linux port. The upstream history is included here, and the [upstream English README](../readme/README.en.md) documents the Windows edition. [AGPL-3.0-or-later license](../LICENSE) · [Third-party notices](../THIRD-PARTY-NOTICES.txt).
