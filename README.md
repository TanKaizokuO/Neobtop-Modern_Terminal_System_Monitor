# neobtop

**A system monitor that knows your GPU, remembers the past, and shows your containers.**

![neobtop's main screen, with made-up data from demo mode](docs/overview.png)

neobtop is an independent project inspired by [btop++](https://github.com/aristocratos/btop) by Jakob P. Liljenberg (aristocratos). It shares no code with btop and isn't affiliated with it. If you want the original, use it: it's excellent.

> **Status:** in development, not released. See [what has been tested](#what-has-been-tested).

## What it does

- **Read it from across the room.** The main screen is one big block and a few small ones: each GPU, the processor, memory and the fullest disk. Every block fills to its current level like a tank, with the last few minutes as a fainter shape behind it. Memory and disks turn red at 90%. Press `1` to `9`, or click a block, to make it the big one; the list and timeline follow.
- **See what is using it.** Press `m` for memory, `c` for the processor or `g` for the GPU. Each app is a block as large as its share, with a list below that says where it goes, such as "8 web pages hold 2.5 GB". Helpers count towards the app that started them. Press `Enter` to open an app and see its parts.
- **See what grew.** Press `w` to compare memory now with an hour ago, app by app.
- **GPU per app.** GPU use and GPU memory are columns in the process list, next to CPU and memory, coloured by the card each app runs on. NVIDIA, AMD and Intel work without special build options.
- **Look back in time.** neobtop saves what it sees. Press `←` to go back, or `[` to jump to the last spike, and the whole screen shows that moment, including the processes.
- **Grouped by app.** One line for a browser and its 20 processes, with what each one is. Press `Enter` to open it.
- **Containers and services.** Docker, Podman, and the system's own services, with their CPU and memory. Start, stop and restart them.
- **Alerts and data for other tools.** Desktop and webhook alerts, JSON output, and a Prometheus endpoint.

![The memory screen, with made-up data from demo mode](docs/memory.png)

![The GPU screen, with made-up data from demo mode](docs/gpu.png)

## Run it

You need a recent [Rust](https://rustup.rs).

```sh
git clone https://github.com/TanKaizokuO/Neotop-GPU_Aware_System_Monitor
cd Neotop-GPU_Aware_System_Monitor
cargo build --release
./target/release/neobtop          # or: neobtop --demo, to try it with made-up data
```

The first time it opens, a short tour teaches the main keys on your own screen. `q` leaves it. To see it again, choose Tour in the menu or run `neobtop --tour`.

Press `Esc` for a menu you can search, or `?` for all keys. The main ones:

| Key | Does |
| --- | --- |
| `1` to `9` | choose the big block; click it to open it |
| `m` `c` `g` | see which apps use the memory, processor or GPU |
| `w` | see whose memory grew |
| `n` `d` | open network or disks |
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

History is saved while neobtop is open. To record all the time and get alerts when it's closed:

```sh
neobtop recorder enable     # start now and at every login
neobtop recorder disable    # stop and remove it
```

History stays on your machine, in files only your user can read. It keeps 7 days, up to 300 MB. Command lines are saved with likely passwords and keys masked. Masking works by pattern, so it can miss some; set `save_commands = false` to leave command lines out. `neobtop history clear` deletes everything.

## Use it from scripts

```sh
neobtop json                # one reading
neobtop json --watch 5      # one line every 5 seconds
```

For Prometheus, set `enabled = true` under `[prometheus]` in the settings and run the recorder. It listens on `127.0.0.1:9877` unless you change it.

## Settings

Press `,` to change the common settings: the first screen, colours, °C or °F, how long history is kept, read-only mode and more. They are saved in a settings file, and your own comments in it stay. `neobtop config` shows where the file is. There are dark and light themes, and one that uses your terminal's own 16 colours. `neobtop config --example` prints one with every setting explained.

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

neobtop runs on a Linux laptop with Intel graphics, where its figures were compared with the system's own tools. Automated tests run on Linux, macOS and Windows for every change, but nobody has used the macOS or Windows version yet. NVIDIA, AMD and Apple GPU support is written but hasn't been tried on real cards.

## License

[Apache 2.0](LICENSE)
