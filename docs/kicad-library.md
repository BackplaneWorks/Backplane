# Bundled KiCad library

The hub reads the selected Backplane runtime’s default library tables when it starts, after installation and when the KiCad path changes. It adds missing Backplane entries by nickname to the user’s tables for that settings version. Existing entries keep their definitions. The hub remembers names it has seen so removed entries stay removed. It backs up each table before replacing it and leaves stock KiCad tables alone.

Backplane library URIs use `${BACKPLANE_KICAD_LIBRARY}`. See `native/host/src/kicad/libtables.rs` for table selection and merging and `native/host/src/kicad/klib.rs` for library paths.
