# Where this differs from the specification

Everything below was measured on Windows 11 with the pinned tools: Verilator 5.054, Icarus Verilog 14
devel, Yosys 0.72, UVM 1800.2-2020.3.2, Zed 1.33.0.

## Toolchain

| Specification | Implementation | Reason |
| --- | --- | --- |
| Verilator as shipped | Stack reserve of `verilator_bin.exe` raised from 1 to 256 MiB | It overflows the stack on a FIFO of three modules. |
| `PATH` with five directories | `mingw-llvm/busybox/bin` added | Verilator's makefiles call `make`, `sh`, `xargs`, `cat`; Windows has none of them. |
| | `z3` next to Verilator | Its runtime solves UVM constraints with it. |
| | static `zlib` and `lz4` in the compiler | Needed to link the FST writer. |
| `YOSYS_DATADIR` | set, without effect | Yosys looks next to its own executable. |
| Quote paths with spaces | Short 8.3 names, or a build directory below `%ProgramData%\vide-desktop` | GNU make cannot build in a path with spaces, quoted or not. `\\?\` paths fail in every tool. |

## Simulation

| Specification | Implementation | Reason |
| --- | --- | --- |
| `+ntb_random_seed=<k>` | additionally `+verilator+seed+<k>` | Verilator ignores the former: all seeds were the same run. Icarus is seeded through `$urandom(seed)`. |
| `--trace-fst` | additionally a bound module that calls `$dumpvars` | Without that call no waveform is written. |
| `+define+VERILATOR`, `+define+UVM_REGEX_NO_DPI` | left out | The first is predefined, and redefining it conflicts with the second inside UVM. |
| `-Wno-...` for UVM | a scoped `.vlt` waiver, and `-Wno-fatal` | Global switches hide the same warnings in user code. Warnings end the build by default. |
| | the width warning for `randomize()` is dropped | Verilator gives it for every correct call. |
| `[1..N]` | `"1..20"` | TOML has no ranges. |
| The regular expression for UVM messages | a parser | It matched 7 of 19 messages of a real run. It drops components with an index (`agents[0].driver`) and messages without a file, among them `UVM_FATAL` for an unknown test. |
| A seed needs the UVM summary to pass | only if the top module uses UVM | A directed testbench in a UVM project never prints one. |
| `vvp sim.vvp -fst` | `vvp -N sim.vvp -fst` | Without `-N` a `$stop` ends with success. |
| Kill the job | A stop file first, the job after 3 s | A killed simulation leaves an FST file that cannot be read. |
| `TEMP` as inherited | the folder of the run, for the simulation itself | The FST writer of both engines makes temporary files in it whose names collide. Of 700 Icarus runs, 24 at a time, 91 failed; none with a folder of their own. |
| `-O0` cuts compile time by 3x | 1.4x | 87 s instead of 126 s for the UVM example. |
| Fast lint in under 1 s | RTL only, 0.13 s | With UVM it takes 14 s. |
| `--xml-only` for the ports | `--json-only` | Verilator has removed the XML output. |
| All files of `files` are built | only those the top module needs | An imported folder has several testbenches, and code that is broken or for another tool. *Design* lists what is left out. |

## Waveform and schematic

| Specification | Implementation | Reason |
| --- | --- | --- |
| `wellen::simple::Waveform::read_from_file` | `wellen::viewers` | There is no such function, and the simple interface reads whole files. |
| `source_loc` of a signal | an index of the sources | Wave files have locations for scopes only, and those of Verilator have none. |
| `read_verilog -sv` | with `slang` as a second attempt | Yosys rejects `import pkg::*` in a module header. |
| `proc; opt_clean` | additionally `flatten` | Otherwise a cone ends at every module border. |

## Language support

| Specification | Implementation | Reason |
| --- | --- | --- |
| `workspace/didChangeConfiguration` | sent; in addition svls is restarted, and Verible finds a new filelist | Neither server acts on the notification. |
| Two language servers | with a small set of lint rules in `.sv-cache` | Their own defaults are matters of style: 733 remarks for the 32 correct files of verilog-axis, now 0. Files of the project replace them. |
| | "parse error" of svls is not shown | It gives up on valid code. |
| | syntax errors come from Verible's formatter | Its server hides them behind "preprocessing error ... might not be defined before". |
| `verible-verilog-format` | through the server, not as an external formatter | Zed would turn the line ends of a file from CRLF to LF, and would run it in a folder that is not trusted. |
| Format on save | off | Verible's style differs from that of most existing code. |
| No ligatures were asked for or against | off in the editor and in the panels | They draw the non-blocking assignment `<=` as "less or equal". |
| Extensions | the language names of an extension for Verilog are ignored | Zed prefers what is built in. |

## Projects and files

| Specification | Implementation | Reason |
| --- | --- | --- |
| Update `ide.toml` when a file appears | more than 12 files at once only after a question | They come from an archive or another branch. Switching a Git branch changes nothing. |
| `eda::NewUvmComponent` creates a file | a `.svh`, which is added to the package of its directory | A class outside a package cannot be used by the testbench. |
| Open the new project as a worktree | in a window of its own if the present one has a project | Zed would put a second project behind its list of AI threads. |
| Restricted Mode | the folder of the wizard is trusted at once, an imported one is not | The first was empty a moment ago. |
| Entries in the context menu | only in a folder with an `ide.toml` | They write to it. |

## Window

| Specification | Implementation | Reason |
| --- | --- | --- |
| One global state | one for each window; the global one is that of the window in front | Two projects can be open at a time. |
| Six events | additionally `OpenSource(Location)` | The panels have no editor of their own. |
| F5, Shift+F5, Ctrl+Shift+L, Ctrl+Shift+G | the first two in the whole window of a project, the others in Verilog files and EDA panels | In Zed they run and stop the debugger, select all matches and open the Git panel. Outside a project nothing changes. |
| One call to `eda_integration::init` | `zed/zed.patch` also gives Zed places for a toolbar, an activity bar, tabs below the editor and entries in its context menu. The rest of it is the name, the updater, and leaving out services | Zed has none of these places, and no switch for its services. |
| Zed's defaults | menus in the title bar; Files, Git and Outline on the left, the agent on the right; icons and error marks on tabs; a window for each project | They are defaults. The settings of the user win. |
| Name and folders of Zed | `vide.exe`, `%APPDATA%\vide-desktop`, `%LOCALAPPDATA%\vide-desktop` | Zed asks forks to use neither its name nor its logo. Two versions on one database would damage it. |
| Services of Zed Industries | none: account, collaboration, hosted models, extension gallery, telemetry. `server_url` in the settings names no server, and what needs one is hidden | Zed's terms allow access only by the means that Zed Industries provides. |
| Calls and screen sharing of Zed | not compiled in | They need its server, and WebRTC would bring video codecs with patents and licences of their own. |
| Updates from Zed | from the releases of this repository, with the same updater | The others would replace VIDE with Zed. |
| Servers for SSH and WSL projects | Zed's own, of the same version, from its releases on GitHub | They have not been changed. |

Zed only watches a directory that Git ignores once it has been opened in *Files*. In a project inside
such a directory, files that other programs create are noticed late.

## Not verified

- Linux: the process handling has a Unix branch that has never been compiled.
- A real compute farm: the client is tested against a server in the test suite. The panels show local
  waveforms only; `eda_remote` can open remote ones, but nothing in the user interface calls it.
- FSDB files, which need a commercial reader on the farm.
- A build of the editor with link-time optimisation.
- Remote projects through SSH and WSL. The server for them is Zed's, and the address of its download has
  been checked, but no project has been opened that way.
- The toolbar, bars and forms have been tested by hand. What they call has automatic tests.
