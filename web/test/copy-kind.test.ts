import { describe, expect, test } from "bun:test";
import { prefillText } from "../src/copy-kind";

// The same cases as native/host/src/md/copy.rs and native/gpui/src/screens/term.rs, so the web draws what the desktop draws.
describe("copy kinds (parity with host md/copy.rs)", () => {

  test("Run in terminal types the command and never Enter (term.rs prefill_bytes)", () => {
    expect(prefillText("sudo apt-get install -y x\n", false)).toBe("sudo apt-get install -y x");
    expect(prefillText("cd a \\\n  && make\n# done\nmake install", false)).toBe("cd a    && make && make install");
    expect(prefillText("make\nmake install\n", true)).toBe("make\nmake install");
    expect(prefillText("a\x1bb", true)).toBe("ab");
  });
});
