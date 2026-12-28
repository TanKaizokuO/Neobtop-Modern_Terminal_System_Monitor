# neotop

**A system monitor that knows your GPU, remembers the past, and shows your containers.**

![neotop's main screen on a laptop with Intel graphics, showing real readings](docs/real-intel.png)

*Real data from a laptop with Intel graphics. neotop ran in a container with a few test programs, so the list and the GPU figures cover only those. The graphics block was made the big one by pressing `2`; on a laptop like this neotop starts with the processor.*

neotop is an independent project inspired by [btop++](https://github.com/aristocratos/btop) by Jakob P. Liljenberg (aristocratos). It shares no code with btop and isn't affiliated with it. If you want the original, use it: it's excellent.

> **Status:** early version, still in development. GPU support has been used only on Intel graphics. NVIDIA, AMD and Apple support is written but untested on real cards. See [what has been tested](#what-has-been-tested).

## What it does

- **Read it from across the room.** The main screen is one big block and a few small ones: each GPU, the processor, memory and the fullest disk. Every block fills to its current level like a tank, with the last few minutes as a fainter shape behind it. Memory and disks turn red at 90%. Press `1` to `9`, or click a block, to make it the big one; the list and timeline follow.
- **See what is using it.** Press `m` for memory, `c` for the processor or `g` for the GPU. Each app is a block as large as its share, with a list below that says where it goes, such as "8 web pages hold 2.5 GB". Helpers count towards the app that started them. Press `Enter` to open an app and see its parts.
- **See what grew.** Press `w` to compare memory now with an hour ago, app by app.
- **See what fills the disk.** Press `d` and choose Scan for your home folder or a whole disk. The scan lists its folders with the largest first, each with its share, number of items and last change. Press `Enter` to open a folder and `Esc` to go back up. It only looks; nothing is changed or deleted.
- **GPU per app.** GPU use and GPU memory are columns in the process list, next to CPU and memory, coloured by the card each app runs on. NVIDIA, AMD and Intel need no special build options, though only Intel has been tried on real hardware.
- **Look back in time.** neotop saves what it sees. Press `←` to go back, or `[` to jump to the last spike, and the whole screen shows that moment, including the processes.
- **Grouped by app.** One line for a browser and its 20 processes, with what each one is. Press `Enter` to open it.
- **Containers and services.** Docker, Podman, and the system's own services, with their CPU and memory. Start, stop and restart them.
- **Alerts and data for other tools.** Desktop and webhook alerts, JSON output, and a Prometheus endpoint.

![neotop's main screen, with made-up data from demo mode](docs/overview.png)

*Demo mode: all data in this picture is made up.*

![The memory screen, with made-up data from demo mode](docs/memory.png)

*Demo mode: all data in this picture is made up.*

![The GPU screen, with made-up data from demo mode](docs/gpu.png)

*Demo mode: all data in this picture is made up.*

## Install

| System | Download | Then |
| --- | --- | --- |
| Debian, Ubuntu, Mint | `.deb`: [x86_64](https://github.com/TanKaizokuO/Neotop-Modern_Terminal_System_Monitor/releases/latest/download/neotop-linux-x86_64.deb), [ARM64](https://github.com/TanKaizokuO/Neotop-Modern_Terminal_System_Monitor/releases/latest/download/neotop-linux-arm64.deb) | `sudo apt install ./neotop-linux-*.deb` |
| Fedora, RHEL, Rocky, Alma | `.rpm`: [x86_64](https://github.com/TanKaizokuO/Neotop-Modern_Terminal_System_Monitor/releases/latest/download/neotop-linux-x86_64.rpm), [ARM64](https://github.com/TanKaizokuO/Neotop-Modern_Terminal_System_Monitor/releases/latest/download/neotop-linux-arm64.rpm) | `sudo dnf install ./neotop-linux-*.rpm` |
| Arch, Manjaro | `.pkg.tar.zst`: [x86_64](https://github.com/TanKaizokuO/Neotop-Modern_Terminal_System_Monitor/releases/latest/download/neotop-linux-x86_64.pkg.tar.zst) | `sudo pacman -U neotop-linux-*.pkg.tar.zst` |
| Any other Linux with glibc 2.28 or newer | `.tar.gz`: [x86_64](https://github.com/TanKaizokuO/Neotop-Modern_Terminal_System_Monitor/releases/latest/download/neotop-linux-x86_64.tar.gz), [ARM64](https://github.com/TanKaizokuO/Neotop-Modern_Terminal_System_Monitor/releases/latest/download/neotop-linux-arm64.tar.gz) | `sudo tar -xzf neotop-linux-*.tar.gz -C /usr/local/bin neotop` |
| macOS, Apple silicon and Intel | [`.pkg`](https://github.com/TanKaizokuO/Neotop-Modern_Terminal_System_Monitor/releases/latest/download/neotop-macos.pkg) or [`.tar.gz`](https://github.com/TanKaizokuO/Neotop-Modern_Terminal_System_Monitor/releases/latest/download/neotop-macos.tar.gz) | open the `.pkg` |
| Windows, 64-bit | [`.exe`](https://github.com/TanKaizokuO/Neotop-Modern_Terminal_System_Monitor/releases/latest/download/neotop-windows-x86_64.exe) | rename it to `neotop.exe`, put it in a folder you'll keep, and run it from a terminal there |

Then run `neotop`, or `neotop --demo` to try it with made-up data.

The macOS and Windows files aren't signed, so the system warns you the first time. On macOS, go to System Settings, Privacy & Security, and choose Open Anyway. On Windows, choose More info, then Run anyway. To check a download, compare it with [SHA256SUMS](https://github.com/TanKaizokuO/Neotop-Modern_Terminal_System_Monitor/releases/latest/download/SHA256SUMS).

neotop doesn't update itself. To update, install the newer file the same way.

### Let an AI agent install it

Paste this into Claude Code, Codex, Cursor or any agent that can run commands:

```text
Install neotop, a terminal system monitor, on this computer.

Files are at https://github.com/TanKaizokuO/Neotop-Modern_Terminal_System_Monitor/releases/latest/download/<file>

1. Find the operating system, the processor type and, on Linux, the package manager. Choose one file:
   - apt: neotop-linux-x86_64.deb or neotop-linux-arm64.deb
   - dnf: neotop-linux-x86_64.rpm or neotop-linux-arm64.rpm
   - pacman, x86_64 only: neotop-linux-x86_64.pkg.tar.zst
   - other Linux with glibc 2.28 or newer: neotop-linux-x86_64.tar.gz or neotop-linux-arm64.tar.gz
   - macOS, any Mac: neotop-macos.tar.gz
   - Windows, 64-bit: neotop-windows-x86_64.exe
   If none fits (Alpine, for example), tell me and stop.
2. Download it and SHA256SUMS to a temporary folder. Check that the file's SHA-256 matches its line. If it doesn't, stop.
3. Install it:
   - .deb, .rpm, .pkg.tar.zst: use the package manager on the downloaded file. Ask me before using sudo. If sudo needs a password you can't enter, give me the command to run.
   - .tar.gz: extract only the program, neotop, into ~/.local/bin.
   - .exe: save it as %LOCALAPPDATA%\Programs\neotop\neotop.exe.
   If that folder isn't on my PATH, ask me before adding it.
4. Check it with "neotop --version" and "neotop json", which prints one reading and exits. Don't run "neotop" alone: it opens a full-screen program and waits for keys.
5. Don't turn on the background recorder ("neotop recorder enable") unless I ask.
6. Tell me what you installed, where it is and how to remove it. Then tell me to run "neotop" to open it, or "neotop --demo" to try it with made-up data.
```

### Build it yourself

You need a recent [Rust](https://rustup.rs).

```sh
git clone https://github.com/TanKaizokuO/Neotop-Modern_Terminal_System_Monitor
cd Neotop-Modern_Terminal_System_Monitor
cargo build --release
./target/release/neotop
```

## Use it

The first time it opens, a short tour teaches the main keys on your own screen. `q` leaves it. To see it again, choose Tour in the menu or run `neotop --tour`.

Press `Esc` for a menu you can search, or `?` for all keys. The main ones:

| Key | Does |
| --- | --- |
| `1` to `9` | choose the big block; click it to open it |
| `m` `c` `g` | see which apps use the memory, processor or GPU |
| `w` | see whose memory grew |
| `n` `d` | open network or disks; the disk screen can scan what takes up the space |
| `C` `G` | show every processor thread, or every graphics card |
| `o` `s` `a` | open containers, services or alerts |
| `Enter` | open a group, or show a process's details |
| `i` | show details: what started it, its folder, open ports and memory over the last hour |
| `/` | filter by name, project, command, user or pid |
| `x` | end, pause, restart and so on; always asks first |
| `←` `→` `[` `]` | move through time; jump between spikes |
| `L` | return to now |
| `,` | settings |

## Record in the background

History is saved while neotop is open. To record all the time and get alerts when it's closed:

```sh
neotop recorder enable     # start now and at every login
neotop recorder disable    # stop and remove it
```

History stays on your machine, in files only your user can read. It keeps 7 days, up to 300 MB. Command lines are saved with likely passwords and keys masked. Masking works by pattern, so it can miss some; set `save_commands = false` to leave command lines out. `neotop history clear` deletes everything.

## Use it from scripts

```sh
neotop json                # one reading
neotop json --watch 5      # one line every 5 seconds
```

For Prometheus, set `enabled = true` under `[prometheus]` in the settings and run the recorder. It listens on `127.0.0.1:9877` unless you change it.

## Settings

Press `,` to change the common settings: the first screen, colours, °C or °F, how long history is kept, read-only mode and more. They are saved in a settings file, and your own comments in it stay. `neotop config` shows where the file is. There are dark and light themes, and one that uses your terminal's own 16 colours. `neotop config --example` prints one with every setting explained.

## What each system can show

| | Linux | macOS | Windows |
| --- | --- | --- | --- |
| NVIDIA | use, memory, power, clocks and temperature; use and memory per process | – | the same |
| AMD, Intel | use and memory, per process | – | use and memory, per process |
| Apple silicon | – | use and memory; use per process | – |
| Battery | yes | not yet | not yet |
| CPU power | with admin rights | not yet | not yet |

On Intel GPUs under Linux, only your own processes are counted unless you use `sudo`.

## What has been tested

neotop runs on a Linux laptop with Intel graphics, where its figures were compared with the system's own tools. Automated tests run on Linux, macOS and Windows for every change, but nobody has used the macOS or Windows version yet. NVIDIA, AMD and Apple GPU support is written but hasn't been tried on real cards.

The x86_64 Linux packages were installed and run on clean Debian 11, AlmaLinux 8, Fedora and Arch systems in containers.

## License

[Apache 2.0](LICENSE)
