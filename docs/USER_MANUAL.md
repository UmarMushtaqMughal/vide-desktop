# VIDE user manual

**Windows desktop · 0.1.1**

Start with the counter below if you want to see a waveform before setting up your own design.
This guide is bundled with the editor: choose **Help → User Manual** and use **Ctrl+F** to find a word.
The [GitHub edition for this release](https://github.com/UmarMushtaqMughal/vide-desktop/blob/v0.1.1/docs/USER_MANUAL.md) has the same text.

**Contents:** [First run](#1-first-run-a-plain-verilog-counter) · [Projects and imports](#2-create-or-import-a-project) ·
[Editor and files](#3-edit-rtl-and-manage-files) · [Run controls](#4-choose-what-to-run) ·
[Waveforms](#5-read-and-format-a-waveform) · [UVM and regressions](#6-debug-a-uvm-regression) ·
[Schematics](#7-trace-logic-in-the-schematic) · [Project configuration](#8-configure-the-build) ·
[Command line](#9-use-the-same-engine-from-a-terminal) · [Troubleshooting and updates](#10-troubleshooting-and-updates).

## 1. First run: a plain Verilog counter

1. Install the Windows x64 **setup** package from the [official releases](https://github.com/UmarMushtaqMughal/vide-desktop/releases/latest).
   Use the file ending in `-setup.exe`, not `-update.exe`. The per-user installer includes the tools;
   no extension download, compiler installation or administrator account is required. The release
   is unsigned. Only run software from a source you trust; the release also includes SHA-256 checksums.
2. Start **VIDE**. In **File → New Verilog Project…**, leave **Verilog-2001 · RTL + Testbench** selected.
   Enter `blink` for **Project Name** and choose a **Target Directory**. This is the *parent*: check
   that the preview ends in `blink`, then choose **Create**. An existing nonempty directory is not overwritten.
3. In **Files**, open `rtl/blink.v` and `tb/blink_tb.v`. The first is the device under test (DUT);
   the second generates a clock, checks reset, count, wrap and hold, and requests a waveform.
   In the top toolbar expect **Top** `blink_tb`, **Engine** `Icarus`, **Mode** `Waveform`.
4. Choose **Run** (or **F5**). Open **Log** at the bottom. Look for `PASS: reset, count, wrap and hold`
   and a passing seed. The first run builds the simulation; a second run without design changes can reuse it.
5. Open **Waveform**, expand the testbench or type `count` into **Find signals**. Click the trace to
   put the cursor on a value. Right-click `count` (or its trace), select **Decimal**, then right-click
   again and choose a colour. At a clock edge the count advances; after 15 it returns to 0.
6. To exercise a failure, temporarily change the *expected* hold value, `check(4'd2)`, at the end of
   the testbench to `check(4'd3)`. Save, run, and look for `FAIL:` in **Log** and a failed seed. Undo the edit,
   save, and run again. This changes only your copy of the example.

## 2. Create or import a project

**From Files:** right-click a local project folder or the background of the Files panel and choose
**New Verilog Project…**. You do not need an existing `ide.toml` to create the first project.
Always check the target path in the wizard. The same action is available from **File**, from
**New → Verilog Project…** in the run toolbar of an open folder, or via **Ctrl+Shift+P** (search
for **New Verilog Project**). These are menus *inside VIDE*.

| Template | When to choose it | What opens on disk |
| --- | --- | --- |
| Verilog-2001 · RTL + Testbench | Plain `.v`, including four-state simulation in Icarus | A counter and self-checking `.v` testbench; Icarus selected |
| Blank RTL | You already know what you want to add | A manifest and empty `rtl` and `tb` folders; add sources and set **Top** before running |
| RTL + Directed Testbench | SystemVerilog without UVM | A `.sv` counter and a directed testbench runnable on either engine |
| UVM Verification Bench | Class-based verification | A DUT, interface, package, sequence, driver, monitor, agent, scoreboard, environment, test and `tb_top`; use Verilator |

**File → New SystemVerilog Project…** starts the same wizard with the SystemVerilog directed bench
selected. Changing the template changes the generated sources, not just their extensions.
[Screenshot of the project wizard](https://github.com/UmarMushtaqMughal/vide-desktop/blob/v0.1.1/docs/new-project.png) (online).
The project name is converted to an HDL identifier for generated module and class names; the folder
keeps the project name you entered.

**Existing RTL folder:** choose **File → Import Verilog Folder…**. If an unconfigured local folder
is already open, choose **Import This Folder**. Import scans source files, headers, include paths
and filelists and proposes a top; it does not move RTL into a new layout. Review the generated
`ide.toml`, especially compile order and top, before running. If a manifest already exists, open
its folder instead of importing again. **Restricted Mode** is intentional: review a downloaded
project and grant worktree trust only when appropriate. Creating a project from a built-in template
and importing someone else's code are not the same trust decision.

## 3. Edit RTL and manage files

- **Files** is the project tree. Its context menu still creates, renames, moves and deletes ordinary
  files and directories. Use **New File** to add another plain `.v` file. The **New Module** generator
  creates a *SystemVerilog* `.sv` module; the testbench generator also emits SystemVerilog, even for a `.v` DUT.
- For **Generate Testbench**, put the cursor inside the desired module and choose **Design → Generate
  Testbench for This File** or the **Testbench** button above the editor. Review parameters and ports,
  then add stimulus and assertions. Generated wiring is a starting point, not a functional test plan.
- **New UVM Component…** asks for a base class, class name and folder. It creates a header and adds
  it to a package. Compile the package, not a second standalone copy of the included class.
- **Design** shows **Flow**, **Hierarchy**, **Tests**, and **Not in This Simulation**. Expand an instance;
  its context menu can open the definition or instantiation or **Make This the Top**. A module outside
  the active simulation may be valid source; it just isn't reachable from the selected top.
- **Ctrl+P** finds a file; **Ctrl+Shift+P** finds a command. **Outline** and breadcrumbs navigate
  declarations. **Search** works across files; **Git** shows changes. Split panes and ordinary editing,
  saving and undo are available alongside the hardware tools. If keys differ in your base keymap,
  search for the command by name or use its visible button.
- Syntax, outlines, snippets, Verible and svls are bundled. In a SystemVerilog file, try typing `aff`
  and selecting the `always_ff` snippet. Use the palette's format command for a file or selection.
  Format on save is off by default; opt in through editor settings. Files with Verilog extensions
  use the built-in SystemVerilog language support; that does not rewrite them into SystemVerilog.
- In a directly managed source list, creating, renaming or removing HDL files updates the manifest.
  External `.f` filelists are not silently rewritten: review the suggestion and choose whether to
  apply it. Use **Add to Project** above an unlisted source when appropriate.

## 4. Choose what to run

| Control | What it decides |
| --- | --- |
| Top | Simulation entry point. For a directed test use the bench, not the DUT. A bare RTL design can use the generated clock/reset harness with Verilator. |
| Test / Verbosity | For UVM, the concrete `uvm_test` and reporting level; **Top** normally stays `tb_top`. |
| Seed | Which single random seed **Run** uses. **All Seeds** instead uses the range in the manifest. |
| Engine | **Verilator** for compiled models and UVM; **Icarus** for supported plain RTL and four-state behaviour. They are not interchangeable for all SystemVerilog. |
| Mode | **Waveform** records a trace; **Fast** prioritizes execution without waveform recording. Change back and rerun if you need a trace. |
| Run / All Seeds / Stop | Run one test, run the regression, or cancel. Wait for the result, not merely the end of compilation. |
| Lint | Check the design with Verilator without running a simulation. Open **Problems** to inspect diagnostics and jump to source. |

Choose **Open ide.toml** on the toolbar for options that do not fit there. **Top**, engine, mode and
UVM settings change the project configuration. **Seed** selects the current run. Smaller window widths
hide some labels; hover for hints. **View → Toggle Run Toolbar** and **Toggle Activity Bar** restore
the bars; bottom tabs open **Problems**, **Log**, **Seeds**, **Waveform**, **Schematic**, and **Terminal**.

If Verilator reports a recognized unsupported construct, **Log** can offer **Run with Icarus**.
Read the reason; it is an option, not an automatic change to the meaning of your test or a UVM fallback.

## 5. Read and format a waveform

**Get a trace.** Run in **Waveform** mode, select a finished seed, then open the bottom **Waveform**
view. You can also open an existing FST, VCD or GHW file from **Files** as its own tab. A trace from
another simulator need not belong to a VIDE project. Source jumps and schematics need matching source
information and, for schematics, an extractable RTL project.

**Find a signal.** Expand a scope with its chevron or filter by part of its hierarchical name, such
as `dut.count`. Clear the filter to return to the hierarchy. Pinned signals also appear at the top of
the unfiltered list. The divider between names/values and traces can be dragged.

**Read a value.** Left-click a trace to place the cursor; near an edge it snaps to the transition.
The value column shows all visible signals at that same time. `N` / `P` steps to the next / previous
transition of the selected signal. Shift-click sets a second marker. The toolbar shows the time
difference and, for a nonzero separation, the corresponding frequency. A left click changes a cursor;
a right click opens controls **without moving it**.

**Format one signal.** Right-click its **name, value or trace**. You can also select the row and press
**Shift+F10**. Click a choice to apply it; reopen the menu to make another choice. Use **Esc** or
click outside to dismiss it.

| Menu choice | Effect |
| --- | --- |
| Radix: **Hex / Binary / Decimal / Signed / ASCII** | Changes the bus labels and its value at the cursor. Decimal is unsigned; Signed uses two's complement. A four-bit `1111` is `0xF`, `15` or `-1` respectively. `R` cycles formats. Scalar bits don't need a radix. |
| **Color** | Pick a swatch for this signal's known values; hover to read the colour name. **Theme** follows the current theme. The name gains a colour chip. X remains red and Z blue; these are logic states, not failures. |
| **Reset Format** | Returns that row to hexadecimal and the theme trace colour. It does not change other signals or unpin the row. |
| **Copy Name / Copy Value at Cursor** | Copies the hierarchical path or the formatted value. Set a cursor first to enable copying a value. |
| **Pin to Top / Unpin** | Keeps a signal easy to compare with ones in another scope. Space does the same. |
| **Go to Declaration / Show Logic Around It** | Opens matching source or requests the schematic around the signal. These depend on source mapping and synthesizable logic. |
| **Next / Previous Transition** | Moves the cursor by transitions of this signal, not by display pixels. |
| **Set Cursor Here / Set Marker Here / Clear Marker** | Uses the time of the right-click in the trace area. A right-click on the name column has no time coordinate. |

[Screenshot: a decimal bus, its orange trace and the right-click menu](https://github.com/UmarMushtaqMughal/vide-desktop/blob/v0.1.1/docs/waveform-menu.png) (online).

Formatting is a display choice, not a change to the recorded file. It is remembered by hierarchical
name while that viewer is open, including when it loads another seed with the same names; closing the
viewer or application is not a saved waveform layout. ASCII is meaningful for known whole-byte buses.
Unknown values and decimal formats beyond the supported width fall back to a bit/hex representation.

**Navigate time.** Wheel over the trace to zoom at the pointer; middle-drag or Shift+wheel to pan;
Ctrl+wheel scrolls signal rows. **Fit** / `F` shows the entire simulation. `+` / `-` zoom around a
visible cursor. Hatched dense regions mean many transitions fall in a pixel. Zoom in before deciding
that a short pulse is missing. Bus labels are suppressed when they would not fit; the cursor column
still gives a value. Read only the time range and signals you need for large traces.

## 6. Debug a UVM regression

1. Create a **UVM Verification Bench**. Press **Run** once before changing anything. The generated
   scoreboard should pass. **Test** selects the UVM class; **Top** selects the SV module that calls it.
2. For a repeatable sweep, set `[regression]` `seeds = "1..20"` in the manifest, save, then use
   **All 20 Seeds** or **Shift+F5**. Each seed has its own run directory. The first build is shared;
   changing only a seed, test, verbosity or runtime plusarg does not require rebuilding the model.
3. Open **Seeds**. Hover a cell for status; select a finished failed seed to load its log and trace.
   Look for `UVM_ERROR`, `UVM_FATAL`, a missing report summary, timeout, or process failure. A zero
   exit code alone does not make a UVM run pass. **Run failed again** runs only the failures.
4. In **Log**, toggle **Info**, **Warning**, **Error**, **Fatal** or **Output**. Type a component,
   message ID or distinctive text into **Filter messages**. Click a UVM message to open its source line
   and move the waveform cursor to its time; double-click it, or click its time, to bring the waveform
   forward. **Show in Waveform** does the same for the marked message.
5. For a deliberately failing example, take `examples/uvm_alu` from the
   [release source](https://github.com/UmarMushtaqMughal/vide-desktop/tree/v0.1.1/examples/uvm_alu).
   Run all 20 seeds and inspect a scoreboard mismatch. Remove `ALU_PLANTED_BUG` from the defines in
   *your copy* and rerun. This changes compiled RTL, so a rebuild is expected. The example is in the
   repository/source archive; the UVM wizard is built into the installer.

## 7. Trace logic in the schematic

Place the caret on an RTL signal and choose **Schematic** above the file (or **Ctrl+Shift+G** in a
Verilog editor). From a waveform, right-click the signal → **Show Logic Around It** or press `S`.
VIDE extracts a Yosys netlist from the *synthesizable RTL*; a UVM class, testbench-only variable or
signal optimized out of the netlist may have no circuit to show.

Start with **1 hop** to see nearby drivers and loads. Choose **2 hops** for more context, or **Cross
registers** to go beyond flip-flops/memories. Click a wire to highlight it; double-click a named net
to inspect its neighbourhood, or a cell with a source location to open it in the editor. Wheel to
zoom, drag empty space to pan, and use **Fit** to recover the drawing. Grouped cells indicate the
view is bounded; this is a local logic view, not a full-chip schematic. If the wrong hierarchy appears,
set `[schematic] top` to the DUT module instead of the simulation bench.

## 8. Configure the build

`ide.toml` is the shared project description. Edit it in the workspace and save. The editor resolves
a new build graph and refreshes language-server configuration. Fix manifest diagnostics first: a
misspelled key is an error, not a silently ignored setting. Here is a complete minimal configuration
for the `blink` example; paths are relative to that project, not to the installation directory.

```toml
[project]
name = "blink"
top = "blink_tb"

[sources]
files = ["rtl/blink.v", "tb/blink_tb.v"]

[sim]
engine = "icarus"
profile = "debug_waves"

[regression]
seeds = "1..4"
jobs = 2

[schematic]
top = "blink"
```

- **Source order:** list packages before users. Add `include_dirs = ["include"]` and, if needed,
  `defines = { WIDTH = 8 }` under `[sources]`. An include directory is not a substitute for listing
  a translation unit. Use `rtl` and `tb` arrays instead of `files` to classify sources explicitly.
- **Filelists:** a source entry may be `"-f sources.f"` (relative to the workspace) or `"-F ip/ip.f"`
  (entries relative to that filelist). Nested lists are supported. Use forward slashes and quote paths
  with spaces. Review include dirs and macros if a symbol resolves in one tool but not another.
- **Simulation:** `[sim] plusargs = ["+MY_MODE=smoke"]` passes runtime options; `runtime_files` stages
  data such as memory images in each seed directory. `timeout_secs` limits a seed's runtime. Use
  `verilator_flags` or `icarus_flags` for compile options for that engine, not runtime arguments.
- **UVM:** `[uvm] enabled = true`, `test = "my_test"`, `verbosity = "UVM_LOW"`. Set a reproducible
  seed or inclusive range under `[regression]`. Class-level UVM tests require the Verilator flow.
- **Cache:** source, header, define, compile flag or toolchain changes invalidate a build; runtime-only
  changes don't. `[cache] max_size_gb = 4.0` limits build/objects, not waveforms kept from old runs.
  `[waves] memory_budget_mb = 512` controls the waveform signal cache, not total application memory.
- **Results:** `.sv-cache/runs` holds per-run, per-seed output, logs and recorded traces. Treat these
  as generated files; archive a trace before deleting an old run. Don't delete a cache while a job
  is active. Keep source, filelists, `ide.toml` and test data under version control, not build output.

## 9. Use the same engine from a terminal

If you chose the installer option to add commands to PATH, open a **new** terminal. `vide-desktop`
opens the editor; `vide-cli` runs the EDA engine without the GUI. From a directory where a new `blink`
folder is welcome:

```powershell
vide-cli new blink --template verilog
cd blink
vide-cli lint
vide-cli run --engine icarus --seeds 1
vide-cli run --seeds 1..4
vide-cli cone blink_tb.dut.count
vide-desktop .
```

The other template names are `blank`, `directed` and `uvm`. In a source folder without an
`ide.toml`, `vide-cli import . --dry-run` prints the proposed manifest without writing it. Use `vide-cli graph`
to inspect resolved sources, `vide-cli key` to inspect the compile key, `vide-cli cache` for cache
usage and `vide-cli lsp` to regenerate the LSP inputs. `vide-cli toolchain verify` checks the bundled
files against the shipped lock. `vide-cli -C <workspace> run` targets another project, and
`vide-cli run --help` lists supported run options. Use the exit status in scripts rather than matching
coloured terminal output.

## 10. Troubleshooting and updates

| Symptom | What to try |
| --- | --- |
| Editing works but no Run controls | Open the folder containing `ide.toml`, not just a source file; import it if needed, review trust and any manifest error. Local tools need local sources. |
| Can't find New Verilog Project | Check **About** for 0.1.1 or newer. Right-click **Files** rather than an editor buffer, or go to **File → New Verilog Project…**. The waveform has a different context menu. |
| No radix or colour choices | Right-click a **signal**, not a scope, ruler or blank space. Radix applies to vector buses: use `count[3:0]` in the tutorial, not `clk`. |
| Simulation passes but waveform is empty | Use **Mode → Waveform**, rerun, select the finished seed and clear **Find signals**. Check the bench's dump calls and look for a trace under the run directory. Old Fast-mode results do not gain a waveform retroactively. |
| “Up to date” but no new UI | Saving sources is not an application update. Use **VIDE → Check for Updates** and **Restart to Update**; then verify the running version in **About**. |
| Unexpected diagnostics or missing includes | Open **Problems** and look at the first error. Check top, package order, include directories, macros and engine. Use the formatter for layout changes, not for fixing a broken build. |
| Slow first run, fast second run | Expected when Verilator must compile a model. If a source changed, the next compile key changes too. Limit `[regression] jobs` on a busy machine. |
| Integrity check fails | Stop using the mismatched tools. Verify the installation and reinstall the official full setup. Do not delete or regenerate the lock to silence a mismatch. |
| Go to Declaration or Schematic cannot find a signal | Open the matching source project. Third-party traces may lack source locations; tool-generated and optimized nets may not have a one-to-one RTL name. |

**Updates:** VIDE checks GitHub periodically (about hourly) and stages a matching update. If the
toolchain is unchanged, only the editor package is needed. Save work and click **Restart to Update**,
or allow the staged version to take effect on normal exit. You can disable automatic checks with
`"auto_update": false` in user settings. Updates replace the application, not the project's HDL.

For ordinary editor operations, see the upstream guides to the [project panel](https://zed.dev/docs/project-panel),
[worktree trust](https://zed.dev/docs/worktree-trust), and [windows and projects](https://zed.dev/docs/windows-and-projects).
VIDE is an independent fork; Zed-hosted account, collaboration, extension-gallery and model services
are not part of this distribution. The local EDA workflow described here does not require a Zed account.
