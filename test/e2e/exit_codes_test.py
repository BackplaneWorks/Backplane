#!/usr/bin/env python3
"""An e2e script whose checks failed must not exit 0: pairing/proto.py's finish() only RETURNS 1, so its result has to be returned by main() and
main()'s passed to sys.exit. Every script under test/e2e that imports finish is read (nothing is run): python3 -I test/e2e/exit_codes_test.py"""
import ast, pathlib, sys
HERE = pathlib.Path(__file__).resolve().parent


def dropped(src):
    """The lines of `src` that call finish() or main() and drop what it returns."""
    return sorted(n.lineno for n in ast.walk(ast.parse(src)) if isinstance(n, ast.Expr) and isinstance(n.value, ast.Call)
            and isinstance(n.value.func, ast.Name) and n.value.func.id in ("finish", "main"))


def uses_finish(src):
    return any(isinstance(n, ast.ImportFrom) and any(a.name == "finish" for a in n.names) for n in ast.walk(ast.parse(src)))


def main():
    fails = 0
    def expect(what, ok):
        nonlocal fails
        print(("PASS " if ok else "FAIL ") + what); fails += not ok
    expect("a dropped finish() and a bare main() are seen", dropped("def main():\n    finish()\nmain()\n") == [2, 3])
    expect("a returned finish() and sys.exit(main()) are fine", not dropped("def main():\n    return finish()\nsys.exit(main())\n"))
    seen = [(p, s) for p in sorted(HERE.rglob("*.py")) for s in [p.read_text(encoding="utf-8")] if uses_finish(s)]
    expect(f"{len(seen)} scripts end with proto.finish", len(seen) >= 4)
    for p, s in seen:
        at = dropped(s); expect(f"{p.relative_to(HERE)} exits with what its checks say" + (f" (dropped at line {', '.join(map(str, at))})" if at else ""), not at)
    return 1 if fails else 0


if __name__ == "__main__":
    sys.exit(main())
