import { describe, expect, test } from "bun:test";
import { blockIsCommand, inlineKind, lineIsCommand, prefillText } from "../src/copy-kind";

// The same cases as native/host/src/md/copy.rs and native/gpui/src/screens/term.rs, so the web draws what the desktop draws.
describe("copy kinds (parity with host md/copy.rs)", () => {
  test("fenced blocks that hold commands", () => {
    expect(blockIsCommand("sudo apt-get install -y rootlesskit slirp4netns", "")).toBe(true);
    expect(blockIsCommand("cd native/host\ncargo test --offline", "text")).toBe(true);
    expect(blockIsCommand("# set up\nexport A=1\n\nscripts/land.sh", "")).toBe(true);
    expect(blockIsCommand("docker run \\\n  --rm \\\n  img", "")).toBe(true);
    expect(blockIsCommand("anything at all", "bash")).toBe(true);
    expect(blockIsCommand("Get-ChildItem", "powershell")).toBe(true);
    expect(blockIsCommand("$ git status", "")).toBe(true);
    expect(blockIsCommand("RUST_LOG=debug ./target/fast/backplane-hub --foreground", "")).toBe(true);
    expect(blockIsCommand("", "sh")).toBe(false);
    expect(blockIsCommand("fn main() {}", "rust")).toBe(false);
    expect(blockIsCommand("git status", "rust")).toBe(false);
    expect(blockIsCommand('{"a": 1}', "")).toBe(false);
    expect(blockIsCommand("git status\nOn branch main", "")).toBe(false);
    expect(blockIsCommand("Install the tools first.", "")).toBe(false);
    expect(blockIsCommand("# only a comment", "")).toBe(false);
  });

  test("inline spans by kind", () => {
    expect(inlineKind("sudo apt-get install -y rootlesskit slirp4netns")).toBe("cmd");
    expect(inlineKind("git status")).toBe("cmd");
    expect(inlineKind("scripts/land.sh --dry")).toBe("cmd");
    expect(inlineKind("git")).toBeNull();
    expect(inlineKind("https://example.com/a")).toBe("url");
    expect(inlineKind("~/.backplane/home")).toBe("path");
    expect(inlineKind("/usr/bin/env")).toBe("path");
    expect(inlineKind("native/host/src/md/copy.rs")).toBe("path");
    expect(inlineKind("C:\\Users\\h")).toBe("path");
    expect(inlineKind("3552c7cfd")).toBe("hash");
    expect(inlineKind("8e41de6a2c1f0a9b8e41de6a2c1f0a9b8e41de6a")).toBe("hash");
    expect(inlineKind("t1794855320-614")).toBe("id");
    expect(inlineKind("0.16.1")).toBe("id");
    expect(inlineKind("foo()")).toBeNull();
    expect(inlineKind("renderMarkdown")).toBeNull();
    expect(inlineKind("Install the tools")).toBeNull();
    expect(lineIsCommand("Install the tools")).toBe(false);
  });

  test("Run in terminal types the command and never Enter (term.rs prefill_bytes)", () => {
    expect(prefillText("sudo apt-get install -y x\n", false)).toBe("sudo apt-get install -y x");
    expect(prefillText("cd a \\\n  && make\n# done\nmake install", false)).toBe("cd a    && make && make install");
    expect(prefillText("make\nmake install\n", true)).toBe("make\nmake install");
    expect(prefillText("a\x1bb", true)).toBe("ab");
  });
});
