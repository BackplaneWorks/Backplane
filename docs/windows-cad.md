# Windows CAD tools

What the Rust hub does for KiCad and FreeCAD on Windows, and what is proven (see `docs/windows.md` for the port as a whole).

- KiCad's API: the hub speaks KiCad's IPC itself (pure-Rust nng and protobuf, `native/host/src/kicad/`). nng's `ipc://<path>` is the named pipe `\\.\pipe\<path>` on Windows (`plat::ipc`), and a server's socket is found by listing the pipe namespace (`kicad/kipc.rs`). Unit-tested on the Windows runner against a stand-in server; not yet run against a real KiCad.
- Choose Backplane KiCad in Settings → Editors. If no path is set there, you can set `BACKPLANE_KICAD_CLI` in the hub environment to the full path of `bin\kicad-cli.exe`. A stock KiCad does not provide all of Backplane's IPC capabilities.
- The hub's scripts around kicad-cli run in Git for Windows' sh (`docs/windows.md`). KiCad 10 export (`files/export10.rs`) and the release scripts (`files/rv.rs`) normalize Windows paths via `cygpath -m` and run their hub tests on Windows (`scripts/ci-hub-windows-filter.sh`; `a_snapshot_with_a_link_or_an_escaping_sheet_is_refused` stays skipped for POSIX file symlinks), though not yet run against a real KiCad.
- FreeCAD: not run on Windows.

The 0.14 text that was here described the Bun hub, a portable Cygwin shell and `scripts/build-windows-helpers.sh`; none of those exist in this tree.
