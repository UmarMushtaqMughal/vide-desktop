<img src="docs/icon.png" width="96" alt="VIDE icon">

# VIDE

An IDE for SystemVerilog and Verilog on Windows. Simulate with Verilator or Icarus, run UVM
regressions, and follow a failing seed from the message to the source line, the waveform and the logic
around a signal. All tools are bundled and verified, and every one of them is configured from one
`ide.toml`.

**[Download](https://github.com/UmarMushtaqMughal/vide-desktop/releases/latest)** the file that ends in
`-setup.exe` and start it. The **[user manual](docs/USER_MANUAL.md)** walks through every feature; it is
also in the program under *Help → User Manual*.

![A failing seed of the example: the source line and the waveform at the time of the error](docs/editor.png)

## Start

Windows 10 or 11 for x64 and about 2 GB of disk space are enough. The setup program needs no
administrator and brings the compiler, the simulators, UVM and the language servers. It is not signed,
so Windows may show "Windows protected your PC": *More info*, then *Run anyway*.

Choose **New Verilog Project** for plain Verilog-2001, or **New SystemVerilog Project** and take the UVM
bench, then press **Run**. You can also start a Verilog project by right-clicking in *Files*. Or open
[`examples/uvm_alu`](examples/uvm_alu) and press **All 20 Seeds**: three of them fail, on purpose.

VIDE updates itself. It looks for a new release every hour, downloads it, and shows a button in the
title bar that restarts it with the new version. Without that, the new version starts the next time.
*VIDE > Check for Updates* looks at once, and `"auto_update": false` in the settings ends it.

The editor is a modified [Zed](https://github.com/zed-industries/zed) 1.33.0 with all of its features
except the services of Zed Industries: no account, no collaboration, no hosted AI models, no extension
gallery and no telemetry. The agent works with your own API keys, with local models and with external
agents. *Install Dev Extension* adds an extension from a folder.

## The window

| Place | What it has |
| --- | --- |
| Toolbar | Run, Stop, All Seeds, Lint. Top module, UVM test, seed, engine and mode, which are written to `ide.toml` except for the seed. The last result. *New* for modules, testbenches, UVM classes and projects |
| Activity bar, left | Files, Design, Search, Git, Outline, Agent, Settings |
| *Design*, right | Flow (lint, simulate, regression) with the state of each step, module hierarchy, tests with their results, files the simulation does not use |
| Tabs, bottom | Problems, Log, Seeds, Waveform, Schematic, Terminal, Debugger |
| Above a Verilog file | Run this testbench, write a testbench, schematic of the signal at the cursor, add the file to the project |

The *View* menu hides the toolbar and the activity bar. A right click on the button of a panel moves it
to another side. Waveforms of other simulators (`.fst`, `.vcd`, `.ghw`) open from *Files* as a tab.

| Key | In a project |
| --- | --- |
| F5 | Run the selected test and seed |
| Shift+F5 | Run all seeds of the regression |
| Ctrl+F5 | Stop |
| Ctrl+Shift+L | Lint (in Verilog files and EDA panels) |
| Ctrl+Shift+G | Schematic of the signal at the cursor (in Verilog files and EDA panels) |

In the waveform the wheel zooms at the mouse, the middle button drags, a click sets the cursor and
Shift+click a second one. A right click on a signal sets its radix (hex, binary, decimal, signed, ASCII)
and its colour, copies its name or value, pins it, and goes to its declaration or its logic. `n` and `p` go to the next and previous transition of the selected signal, `f`
shows everything, `r` changes the number format, space pins a signal, `s` shows its logic, Enter or a
double click opens its declaration.

![Choose a radix and trace colour by right-clicking a waveform signal](docs/waveform-menu.png)

![The logic around in_valid](docs/schematic.png)

## Projects

![New project](docs/new-project.png)

- **New Verilog Project** and **New SystemVerilog Project** share four templates: Verilog-2001 RTL with a
  self-checking testbench, blank, a directed SystemVerilog bench and a UVM bench. The three nonblank templates run without editing.
- **Import Folder** adds an `ide.toml` to existing sources and changes nothing else. It takes over the
  filelists it finds, or else lists the sources and include directories.
- Files that are created, renamed or deleted, in the editor or outside, are followed in `ide.toml`.
  Comments stay. A `.f` filelist is only changed after a question.
- **New Module**, **New UVM Component** and **Generate Testbench** are also in the context menu of
  *Files*.
- Each project has a window of its own. No tool runs in a folder before you trust it.

## `ide.toml`

```toml
[project]
name = "uvm_alu"
top = "tb_top"                      # top module of the simulation

[sources]
files = ["rtl/alu_pkg.sv", "rtl/alu.sv", "tb/alu_if.sv", "tb/alu_tb_pkg.sv", "tb/tb_top.sv"]
include_dirs = ["tb"]
defines = { WIDTH = 8 }

[sim]
engine = "verilator"                # or "icarus"
profile = "debug_waves"             # or "fast", without waveform

[uvm]
enabled = true
test = "alu_random_test"

[regression]
seeds = "1..20"
```

An entry of `files` can be anything a filelist can have: a file, a glob, `-f`, `-F`, `+incdir+`. All
files are known to the editor, but only those the top module needs are compiled. With `rtl` and `tb`
instead of `files` you say yourself which is which. Without a testbench, a C++ driver with clock and
reset is generated. All settings and their defaults are in `crates/eda_manifest/src/manifest.rs`.

## Problems in the editor

Verilator, svls and Verible report to *Problems* and to the source. As installed, the language servers
only report mistakes, not style. A `.svlint.toml` or `.rules.verible_lint` in the project replaces these
rules. Verible formats a file or a selection; the setting `format_on_save` makes it do so on every save.
If Verilator does not support something in the design, VIDE offers to run the same seeds with Icarus.

## Command line

`vide-cli` is the same engine for scripts and CI. Its exit code is 0 only if everything passed.
`vide-desktop` opens files and folders in the editor. The setup program puts both into `PATH`.

```powershell
vide-cli new my_fifo --template uvm
vide-cli new blink --template verilog
vide-cli import path\to\rtl
vide-cli testbench rtl\fifo.sv
vide-cli lint
vide-cli run --seeds all
vide-cli cone tb.dut.full
vide-cli toolchain verify
vide-desktop my_fifo
```

## Build it yourself

```powershell
tools\fetch-toolchains.ps1    # 800 MB download, 1.3 GB installed
tools\build-zed.ps1           # vendor\zed\target\release-fast\vide.exe
tools\package.ps1             # target\package\VIDE-…-setup.exe and the other files of a release
```

Rust 1.100 comes from `rust-toolchain.toml`. `build-zed.ps1` needs what Zed itself needs on Windows:
Visual Studio with the C++ workload and its Spectre-mitigated libraries, a Windows SDK and CMake. Pass
`-WithoutSpectreLibraries` if that component is missing.

`tools\prepare-zed.ps1` makes the sources of the editor in `vendor\zed` from Zed's: it puts the icons
in `zed/overlay` over Zed's, applies `zed/zed.patch` and replaces the name in texts that people read.
`git diff` there shows what belongs in the patch, and `-SavePatch` writes it. The name of the program is
in `product.toml`.

## Release

Change the number in the file `VERSION` and push it to `main`. GitHub Actions then builds the packages,
installs and tests them, and publishes them as `v<VERSION>`. Every installed copy updates itself from
there. If the tools have not changed, it downloads only the editor.

*Release* can also be started by hand in the Actions tab. It then only builds, and the files are
attached to the run.

| Workflow | What it does |
| --- | --- |
| `ci.yml` | Format, lints and tests of the crates, tests with the real tools, whether the changes fit Zed. On every push |
| `editor.yml` | Tests of `eda_integration` and of the updater, in Zed's workspace |
| `release.yml` | Packages, their test and the release |

To sign the program, `tools/package.ps1` would have to run `signtool` on the programs and the packages.
That needs a certificate.

## Source code

| Crate | Purpose |
| --- | --- |
| `eda_core` | Types shared by all: diagnostics, UVM events, results, build keys |
| `eda_manifest` | `ide.toml` and filelists to one `BuildGraph`, build keys, files for the language servers |
| `eda_toolchain` | Verified tools, scrubbed environment, job objects |
| `eda_sim` | Verilator and Icarus, build cache, seeds, UVM log |
| `eda_wave` | Waveforms: lazy loading and reduction to pixels |
| `eda_netlist` | Yosys netlist, cone of influence, layout |
| `eda_project` | Templates, import, testbenches, module hierarchy, changes to `ide.toml` |
| `eda_proto`, `eda_remote` | gRPC contract and client for a compute farm |
| `eda_panels` | Log, seeds, waveform and schematic in GPUI, and the state they share |
| `eda_integration` | Everything that needs Zed: language, servers, toolbar, bars, panels, forms |
| `eda_update` | Which release is the newest, and which package of it fits |
| `eda_product` | The name of the program, from `product.toml` |
| `eda_cli`, `eda_workbench` | Command line, and the panels in a window without the editor |

To work on the panels without building Zed, run
`cargo run --release -p eda_workbench -- examples\uvm_alu` ([picture](docs/workbench.png)). Where the
implementation differs from the specification, and why: [docs/deviations.md](docs/deviations.md).

`cargo test --workspace` needs no tools. With the toolchain installed,
`cargo test --release -p eda_sim -p eda_netlist -p eda_project -- --include-ignored` runs the real ones.
The tests of `eda_integration` belong to Zed's workspace: `cargo test -p eda_integration` in
`vendor\zed`. `cargo run --release -p eda_workbench --example frames -- waves.fst` measures the time per
frame of the waveform.

## Licences

GPL-3.0-or-later, as Zed. `eda_core`, `eda_wave` and `eda_proto` are Apache-2.0, so that a
closed-source farm can use the contract and the same reduction of waveforms.
[`licenses/THIRD_PARTY.md`](licenses/THIRD_PARTY.md) lists the bundled tools, their licences and where
their source code is.

VIDE is a modified version of Zed, changed since December 2026. It is not made, endorsed or supported by
Zed Industries, whose trademarks Zed's name and logo are. It is also not the
[Vide](https://github.com/pascal-lab/vide) of the PASCAL Research Group at Nanjing University.
