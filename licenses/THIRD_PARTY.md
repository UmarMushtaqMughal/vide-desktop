# Software in this program

VIDE is free software under the GNU General Public License, version 3 or later (`LICENSE-GPL`). It is
a modified version of **Zed 1.33.0**, changed since December 2026. It is not made, endorsed or
supported by Zed Industries, Inc. It is also a different program from *Vide* of the PASCAL Research
Group at Nanjing University (<https://github.com/pascal-lab/vide>).

The setup program also installs the tools below. They are separate programs, which the editor
starts. Their licences are in the folder `licenses/tools`, or next to the tool in `toolchains`.

Every release on <https://github.com/UmarMushtaqMughal/vide-desktop/releases> has a file
`VIDE-…-source.zip`. It contains the source code of this version of the editor, with everything needed
to build it, and that of BusyBox and Icarus Verilog.

## The editor

| Component | Licence | Source code |
|---|---|---|
| Zed 1.33.0 | GPL-3.0-or-later | <https://github.com/zed-industries/zed/tree/v1.33.0> |
| GPUI | Apache-2.0 | <https://github.com/zed-industries/gpui> |
| Rust libraries, icons, themes | see `licenses/editor.md` | <https://crates.io> |
| Fonts IBM Plex Sans and Lilex | OFL-1.1, `ibm-plex-sans.txt`, `lilex.txt` | <https://github.com/IBM/plex>, <https://github.com/mishamyrt/Lilex> |
| LMDB | OLDAP-2.8, `lmdb.txt` | <https://github.com/LMDB/lmdb> |
| Zstandard | BSD-3-Clause, `zstd.txt` | <https://github.com/facebook/zstd> |
| ConPTY and OpenConsole of Windows Terminal | MIT, `conpty.txt` | <https://github.com/microsoft/terminal> |

## Tools

| Component | Version | Licence | Source code |
|---|---|---|---|
| Verilator | 5.054 | LGPL-3.0-only or Artistic-2.0, `toolchains/verilator/LICENSE` | <https://github.com/verilator/verilator/tree/v5.054>, built by [MSYS2](https://packages.msys2.org/base/mingw-w64-verilator) |
| Z3 | 4.15.5 | MIT, `z3.txt` | <https://github.com/Z3Prover/z3> |
| Icarus Verilog | 14.0 devel, f3017beb | GPL-2.0-or-later, `iverilog.txt` | <https://github.com/steveicarus/iverilog/tree/f3017beb4721b249d3d0acd78506311f9a39f198> |
| Yosys | 0.72+141, af1f8ac0 | ISC, `yosys.txt` | <https://github.com/YosysHQ/yosys/tree/af1f8ac0d64f77b60b09d7a601bcbd9be7da8296> |
| ABC | as in Yosys | MIT-like, `abc.txt` | <https://github.com/YosysHQ/abc> |
| Yosys with slang, by YoWASP | 0.72.0.0.post1310 | ISC and MIT, `yosys.txt`, `slang.txt`, `yosys-slang.txt` | <https://github.com/YoWASP/yosys> |
| Wasmtime | 52.0.1 | Apache-2.0 WITH LLVM-exception, `wasmtime.txt` | <https://github.com/bytecodealliance/wasmtime/tree/v52.0.1> |
| svls | 0.2.14 | MIT, `svls.txt` | <https://github.com/dalance/svls/tree/v0.2.14> |
| Verible | 0.0-4318 | Apache-2.0, `verible.txt` | <https://github.com/chipsalliance/verible/tree/v0.0-4318-g18044dc8> |
| UVM 1800.2 for Verilator | 2020.3.2 | Apache-2.0, `toolchains/uvm/LICENSE.txt` | <https://github.com/chipsalliance/uvm-verilator/tree/1eab10a7995c7846dcad7305b995ddb265880433> |
| Clang, LLD, compiler-rt, libc++ (llvm-mingw 20261215) | 23.1.8 | Apache-2.0 WITH LLVM-exception, `toolchains/mingw-llvm/LICENSE.TXT` | <https://github.com/mstorsjo/llvm-mingw/tree/20261215> |
| mingw-w64 | as in llvm-mingw | several permissive ones, `toolchains/mingw-llvm/x86_64-w64-mingw32/share/mingw32` | <https://github.com/mingw-w64/mingw-w64> |
| GNU Make | as in llvm-mingw | GPL-3.0-or-later, `toolchains/mingw-llvm/share/make/COPYING.txt` | <https://ftp.gnu.org/gnu/make/> |
| BusyBox for Windows | 1.38.0.git-5894-g1f493261d | GPL-2.0-only, `toolchains/mingw-llvm/busybox/LICENSE.txt` | <https://github.com/rmyorston/busybox-w32/tree/1f493261d16be3d984fe8a689f5113dafb6eaaa7> |
| ccache | 4.14.4 | GPL-3.0-or-later, `ccache.md` | <https://github.com/ccache/ccache/tree/v4.14.4> |
| zlib | 1.4 | Zlib, `zlib.txt` | <https://github.com/madler/zlib> |
| LZ4 library | 1.12.0 | BSD-2-Clause, `lz4.txt` | <https://github.com/lz4/lz4/tree/v1.12.0> |

Libraries that come with Icarus Verilog and Yosys in the
[OSS CAD Suite of 2026-12-27](https://github.com/YosysHQ/oss-cad-suite-build):

| Library | Licence | Source code |
|---|---|---|
| libgcc, libstdc++ | GPL-3.0-or-later with the GCC Runtime Library Exception, `gcc-runtime-exception.txt` | <https://gcc.gnu.org/> |
| winpthreads | MIT and BSD-3-Clause, `winpthreads.txt` | <https://github.com/mingw-w64/mingw-w64> |
| GNU Readline, GNU Termcap | GPL-3.0-or-later, GPL-2.0-or-later | <https://ftp.gnu.org/gnu/readline/>, <https://ftp.gnu.org/gnu/termcap/> |
| Tcl | TCL, `tcl.txt` | <https://github.com/tcltk/tcl> |
| libffi | MIT, `libffi.txt` | <https://github.com/libffi/libffi> |
| bzip2 | bzip2-1.0.6, `bzip2.txt` | <https://sourceware.org/bzip2/> |
