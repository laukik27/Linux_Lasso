# Linux Lasso

Process Lasso, but for Linux!

Linux Lasso keeps apps on the CPU cores you choose, and applies that choice again every time they start. It was made with AMD Ryzen X3D CPUs in mind, where games usually run best on the cores with 3D V-Cache and everything else can stay out of their way.

> [!WARNING]
> **Use at your own risk.** This project was built partly with the help of Claude, an AI assistant by Anthropic. Treat all code here with caution, and review it before you run it. It is provided as is, without warranty of any kind, and the author is not responsible for any problems, damage or data loss that come from using it.

## Contents

- [Features](#features)
- [Requirements](#requirements)
- [Installation](#installation)
- [Using the window](#using-the-window)
- [Using the command line](#using-the-command-line)
- [Core groups](#core-groups)
- [How it works](#how-it-works)
- [Limitations](#limitations)
- [Troubleshooting](#troubleshooting)
- [Uninstalling](#uninstalling)
- [Development](#development)
- [License](#license)
- [Disclaimer](#disclaimer)

## Features

- **Saved rules:** always run an app on certain cores. Rules also work for Windows games running through Wine or Proton, using their `.exe` name.
- **Enforcement:** optionally put an app back whenever it, or another tool, changes its cores.
- **CPU priority:** give an app more CPU time when others want the same cores, or make it step back.
- **One-off moves:** move a running app or a single process without saving anything.
- **Automatic core groups:** 3D Cache, Freq and CCD groups are detected from your system, so you don't need to know the core numbers.
- **Usage charts:** total CPU use over the last 60 seconds, the load on each core, and how much memory is in use.
- **Grouped app list:** one row per app with its total CPU and memory use, which expands to show each process. You can sort and search it.
- **Starter rules:** suggested rules for game launchers and everyday apps on supported CPUs.
- **Import and export:** back up your rules or copy them to another PC.
- **Background service:** applies your rules without the window open.

## Requirements

- A 64-bit Linux distro with glibc 2.35 or newer for the packages, such as Ubuntu 22.04, Debian 12 or anything more recent.
- systemd, for the included background service and for CPU priority. Without systemd, you can [build it yourself](#from-source) and start `linux-lasso daemon` another way, but most of the priority feature won't work.
- A Wayland or X11 desktop with OpenGL, for the window.
- A desktop portal such as `xdg-desktop-portal`, for the import and export file dialogs, and to follow the desktop's light or dark mode. Most desktops include one.

It has only been used on a Ryzen 9 9950X3D running Nobara with KDE Plasma. The packages have been test-installed on Fedora 44, openSUSE Tumbleweed, Debian 12, and Ubuntu 22.04 and 24.04, but nobody has confirmed how well it works on other CPUs and desktops yet.

## Installation

### 1. Download the package

Get the file for your distro from the [latest release](https://github.com/laukik27/Linux_Lasso/releases/latest):

| Distro | File |
|---|---|
| Fedora, Nobara, openSUSE | `linux-lasso-<version>.x86_64.rpm` |
| Debian, Ubuntu, Mint, Pop!_OS | `linux-lasso_<version>_amd64.deb` |
| Arch and others | None yet, so install it [from source](#from-source) |

### 2. Install it

Open a terminal in the folder you downloaded it to, and run the line for your distro:

```bash
sudo dnf install ./linux-lasso-*.rpm                          # Fedora, Nobara
sudo zypper install --allow-unsigned-rpm ./linux-lasso-*.rpm  # openSUSE
sudo apt install ./linux-lasso_*.deb                          # Debian, Ubuntu, Mint, Pop!_OS
```

If you have an older copy that you installed by hand, [remove that first](#if-you-installed-an-earlier-version-by-hand).

### 3. Start it

Open **Linux Lasso** from your app menu. The background service, which applies your rules without the window, starts by itself from your next login on. To start it right away:

```bash
systemctl --user daemon-reload
systemctl --user start linux-lasso
```

The service is on for every user of the PC, and does nothing until you make a rule. To turn it off for yourself, run `systemctl --user mask --now linux-lasso`.

### Updating

Download the newer package and install it the same way. Your rules are kept.

### From source

This works on any distro, including Arch. You need `make`, [Rust](https://rustup.rs) 1.95 or newer and a C compiler such as `gcc`.

```bash
git clone https://github.com/laukik27/Linux_Lasso.git
cd Linux_Lasso
make
sudo make install
```

That installs it in `/usr/local` for all users. To install it only for yourself, without root, use this as the last step instead:

```bash
make install PREFIX=~/.local
```

`~/.local/bin` must then be on your `PATH`, or the app menu entry won't work.

Either way, turn on the background service, so your rules apply from the moment you log in:

```bash
systemctl --user daemon-reload
systemctl --user enable --now linux-lasso
```

To update later, run `git pull`, then `make` and the same install command again, and restart the service with `systemctl --user restart linux-lasso`.

### If you installed an earlier version by hand

Versions before the packages were copied into your home folder. Remove that copy first, as it would be used instead of the new one. Your rules are kept.

```bash
systemctl --user disable --now linux-lasso
rm -f ~/.config/systemd/user/linux-lasso.service
rm -f ~/.local/bin/linux-lasso
rm -f ~/.local/share/applications/linux-lasso.desktop
rm -f ~/.local/share/icons/hicolor/scalable/apps/linux-lasso.svg
```

### If the icon is missing

Log out and back in. On KDE Plasma, this does it without logging out:

```bash
dbus-send --session --type=signal /KIconLoader org.kde.KIconLoader.iconChanged int32:0
```

## Using the window

Open **Linux Lasso** from your app menu, or run `linux-lasso`.

The top of the window shows your CPU, its total use, the load on each core, and how much of your memory is in use. The dot beside **Rules active** shows whether the background service is applying your rules; point at it for details. Blue stands for 3D Cache cores and orange for Freq cores throughout the window.

**Running apps** lists what is running now, and marks apps that have a rule. Point at an app's allowed cores to see their numbers, or at its memory percentage to see the amount. Click a column title to sort by it. Right-click an app to:

- **Always run on** certain cores, which saves a rule for every process with that name
- **Move for now to** certain cores, which lasts until the app closes
- Set its **Priority** to High, Normal or Low, which is saved as a rule too
- **Enforce cores** or **Remove rule**, if it has a rule

Click an app with several processes to expand it. Right-clicking one of those processes lets you move only that one.

**Saved rules** lists every rule, including those for apps that aren't running. Click a rule's cores or priority to change them, tick **Enforce** to keep the app on its cores, or click the cross to remove the rule.

The **Rules** button has the starter rules, import and export. The window uses your desktop's font.

**Theme** switches between light and dark. **System**, the default, follows your desktop, also when you change it while the window is open. This needs a desktop portal that shares the setting, as those of KDE Plasma and GNOME do. Without one, the window is dark. Your choice is kept in `~/.config/linux-lasso/window.toml`.

Icons come from your icon theme, and from Steam's own files for its games. Background programs without an icon show a small outline instead, and so does a game with a saved rule until it runs while the window is open.

| Shortcut | Action |
|---|---|
| `Ctrl+F` | Search |
| `Esc` | Clear the search |

## Using the command line

```bash
linux-lasso topology                   # show this PC's cores and groups
linux-lasso add game.exe 3dcache       # save a rule
linux-lasso add firefox 8-11,24-27     # a rule with specific cores
linux-lasso enforce game.exe on        # keep it on those cores (or off)
linux-lasso priority game.exe high     # high, normal or low
linux-lasso list                       # show rules and what they match
linux-lasso remove game.exe            # delete a rule
linux-lasso pin firefox freq           # move a running app, by name or PID
linux-lasso export rules.toml          # back up your rules
linux-lasso import rules.toml          # add rules from a file
linux-lasso import --replace rules.toml   # replace all rules instead
linux-lasso defaults                   # show the defaults for this CPU
linux-lasso defaults --apply           # add starter rules for apps it finds
linux-lasso daemon                     # apply rules without a window
```

Rules are stored in `~/.config/linux-lasso/rules.toml`. You can edit the file by hand, and changes apply within a second or two:

```toml
[[rule]]
app = "game.exe"
cores = "3dcache"
enforce = true      # optional
priority = "high"   # optional, "high" or "low"

[[rule]]
app = "firefox"
cores = "freq"

[[rule]]
app = "backup-tool"
priority = "low"    # cores can be left out
```

If several rules match the same process, the first one in the file is used. Each import first saves your previous rules as `rules.toml.bak`. Versions from before CPU priority was added can't read files that use it.

## Core groups

Only the groups that apply to your CPU are available. Run `linux-lasso topology` to see yours.

| In the window | In commands | Cores |
|---|---|---|
| 3D Cache | `3dcache` | The ones with the larger L3 cache |
| 3D Cache - NZ | `3dcache-nz` | The same, without the first physical core |
| Freq | `freq` | The ones without 3D V-Cache, which reach higher clock speeds |
| CCD0, CCD1, ... | `ccd0`, `ccd1`, ... | Cores that share an L3 cache |
| P-cores, E-cores | `pcores`, `ecores` | Intel hybrid core types (untested) |
| All cores | `all` | Every core |

You can also use core numbers and ranges such as `0-3,16`, or combine them with groups, as in `freq,0`.

### Why "NZ"?

NZ stands for "non-zero". Some games have better 1% lows when they stay off the first core, where Windows tends to run background work. Linux usually spreads that work out more evenly, and the game gets one core less, so compare both options for each game.

### Linux numbers cores differently from Windows

Guides written for Windows often use other core numbers. For example, on a Ryzen 9 9950X3D:

| | Windows | Linux |
|---|---|---|
| 3D Cache | 0-15 | 0-7, 16-23 |
| Freq | 16-31 | 8-15, 24-31 |
| First core | 0-1 | 0, 16 |

### Supported CPU defaults

The Ryzen 9 7900X3D, 7950X3D, 9900X3D and 9950X3D have built-in defaults. On these, the app:

- checks that the detected cores match what the CPU should have
- marks 3D Cache as best for games
- offers starter rules, which put game launchers on 3D Cache and everyday apps such as browsers on Freq

Starter rules are optional and never change rules you already have.

## How it works

The watcher checks for new processes once a second and sets their allowed cores with the kernel's `sched_setaffinity` call. This is a hard limit: the app won't run on any other core, whatever the BIOS or the AMD 3D V-Cache driver prefers.

### Enforcing a rule

A rule normally applies once, when the app starts. With enforcement on, the watcher also checks the app every 3 seconds, and moves any thread that may run outside the chosen cores back onto them. Threads the app has arranged within those cores are left alone, and so are processes you moved with **Move for now to** or `linux-lasso pin`.

Turn it on for apps that don't stay on their cores, such as games that set their own or are changed by GameMode. Most apps don't need it.

### CPU priority

Priority only matters when apps compete for the same cores. A low-priority app still runs at full speed when nothing else needs the CPU.

Linux desktops usually put each app in its own systemd group, and the usual `nice` setting has little or no effect between groups. Linux Lasso therefore changes the CPU weight of the app's whole group, which needs no root access:

| Priority | CPU weight |
|---|---|
| High | 1000 |
| Normal | The system's default, usually 100 |
| Low | 20 |

The watcher checks the weights every 3 seconds, because desktops such as KDE Plasma change them when you switch windows.

Programs started by an app usually share its group, so they also share its priority. For example, High for a game started from Steam raises Steam as well. Low is more careful: if the app isn't the main one in its group, only that app is lowered, using `nice`.

### Memory figures

The RAM bar shows what is in use out of the memory Linux can use, which is a little less than what is installed. Files that Linux only keeps in memory to open them faster don't count as used.

**Memory %** leaves out memory that processes share with each other, as it would otherwise be counted several times for apps such as browsers. The apps therefore add up to less than the RAM bar shows.

### Service and window

The service and the window use the same watcher. Only one of them applies rules at a time, and the other takes over if it stops.

Programs started by an app begin on the same cores as that app. This is why a rule for Steam also covers the games it starts, unless a game has its own rule.

## Limitations

- Without root, it can only move your own processes, not those of the system or other users.
- Rules match exact app names. Wildcards and folder paths aren't supported.
- Unless a rule is enforced, it is applied once per process. If the app or another tool, such as GameMode, changes the cores later, they are not changed back.
- Removing a rule gives the app all cores back, but programs it had already started may keep the old cores until they restart.
- High priority only works for apps that have their own systemd group with CPU control, which leaves out parts of the desktop itself.
- An app lowered with `nice` keeps its low priority until it restarts, even if you change the rule, because Linux doesn't let users raise it again.
- If you stop the service, priorities already set stay until the app closes or the service runs again.
- Automatic load balancing like Process Lasso's ProBalance is not included.

## Troubleshooting

**A rule doesn't seem to work.** Check the **Allowed cores** column while the app runs, or run `linux-lasso list`. If the app isn't matched, its process name may differ from what you expect. Find it under **Running apps**, and right-click it there to make the rule. If the app starts on the right cores but later leaves them, turn on **Enforce**.

**Nothing is applied at all.** Check that the service is running, and look at its log:

```bash
systemctl --user status linux-lasso
journalctl --user -u linux-lasso -f
```

**"Unusual core layout" is shown.** The detected cores don't match what your CPU normally has. Some may be turned off in the BIOS. Rules still work, but the built-in defaults aren't offered.

## Uninstalling

Use the way that matches how you installed it:

```bash
sudo dnf remove linux-lasso       # Fedora, Nobara
sudo zypper remove linux-lasso    # openSUSE
sudo apt remove linux-lasso       # Debian, Ubuntu, Mint
```

If you installed it from source, turn the service off, and then run this in the source folder, with the same `PREFIX` as before:

```bash
systemctl --user disable --now linux-lasso
sudo make uninstall               # or: make uninstall PREFIX=~/.local
```

Your rules stay in `~/.config/linux-lasso`. Delete that folder too if you don't want to keep them. Apps that are still running keep their current cores until you restart them.

## Development

```bash
cargo fmt
make check    # formatting, lints, tests, and the menu entry and app store files
```

`make check` also needs `desktop-file-validate` and `appstreamcli`.

### Building the packages

```bash
make packages
```

This puts the `.rpm` and `.deb` in `dist/`. It needs [Podman](https://podman.io), or Docker with `make packages CONTAINER=docker`, and downloads about 1 GB the first time. Building in a container with an older system is what makes the packages work on more distros than your own.

### Publishing a release

1. Set the new version in `Cargo.toml`, run `cargo build` to update `Cargo.lock`, and add the version to the `releases` in `contrib/io.github.laukik27.linux-lasso.metainfo.xml`.
2. Merge that into `main`, then tag it there and push the tag:

   ```bash
   git tag v0.1.0
   git push origin v0.1.0
   ```

3. GitHub builds both packages and attaches them to a draft release, which takes a few minutes. Look it over on the [Releases page](https://github.com/laukik27/Linux_Lasso/releases), and publish it.

### Files

| File | Purpose |
|---|---|
| `src/main.rs` | Command line |
| `src/daemon.rs` | Watcher that applies the rules |
| `src/moved.rs` | Remembering temporary moves, so enforcement leaves them alone |
| `src/process.rs` | Finding processes and setting their cores |
| `src/priority.rs` | Setting CPU priority |
| `src/topology.rs` | Detecting cores and groups |
| `src/rules.rs` | Loading, saving, importing and exporting rules |
| `src/cpu_defaults.rs` | Defaults and starter rules for known CPUs |
| `src/stats.rs` | CPU use per core and per app, and memory use |
| `src/gui.rs` | Main window |
| `src/appearance.rs` | Light and dark mode |
| `src/icons.rs` | Finding and drawing app icons |
| `src/theme.rs` | Colors, fonts and shared parts of the window's look |
| `src/charts.rs`, `src/lasso_menu.rs`, `src/rules_view.rs`, `src/config_menu.rs` | Parts of the window |
| `contrib/` | systemd service, app menu entry, icon and app store description |
| `packaging/`, `Makefile` | Packages and installation |
| `.github/workflows/` | Building the packages for a release |

Bug reports are welcome. Please include your CPU model, your distro and the output of `linux-lasso topology`.

## License

Linux Lasso is available under the [MIT License](LICENSE).

## Disclaimer

Parts of this project were written with Claude, an AI assistant by Anthropic. AI-written code can contain mistakes that are easy to miss, so use it with caution and review it yourself before relying on it.

The software is provided "as is", without warranty of any kind. You use it entirely at your own risk. The author is not responsible or liable for any issues, damage, data loss or other consequences that come from using it.

Linux Lasso is an independent project. It is not affiliated with or endorsed by Bitsum, the makers of Process Lasso, or by AMD or Anthropic.
