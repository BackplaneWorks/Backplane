// Linux only. BP_E2E_GPUI_TEST points at the GPUI test binary compiled with
// Blood. BP_E2E_DISPLAY must be a private X server, e.g. Xvfb. Only the
// editor inherits this display. The hub and stand-in agent stay headless.
import assert from 'node:assert/strict';
import fs from 'node:fs/promises';
import path from 'node:path';

export async function withDesktopLease({ binary, board, env, hubPid }, run) {
  const editor = process.env.BP_E2E_GPUI_TEST;
  assert.ok(editor && process.env.BP_E2E_DISPLAY && process.env.KICAD_BLOOD_LIB);
  const file = (await fs.readdir(board.dir)).find((f) => f.endsWith('.kicad_pcb'));
  const fixture = path.join(board.dir, file);
  const common = { ...env, BACKPLANE_BLOOD_FIXTURE: fixture };
  // Use the same PID as the hub's authenticated local viewer binding. This
  // fixture exercises peer credential checks but skips full shell startup.
  const pane = Bun.spawn([editor, '--ignored', '--nocapture', 'kicad_blood_embed::embedded_window'], {
    env: {
      ...common, DISPLAY: process.env.BP_E2E_DISPLAY,
      KICAD_BLOOD_LIB: process.env.KICAD_BLOOD_LIB,
      BACKPLANE_BLOOD_FIXTURE_SECS: '85', BACKPLANE_TEST_HUB_PID: String(hubPid),
      ...(process.env.VK_DRIVER_FILES ? { VK_DRIVER_FILES: process.env.VK_DRIVER_FILES } : {}),
    },
    stdout: 'inherit', stderr: 'inherit',
  });
  let agent;
  try {
    agent = Bun.spawn([binary, '--ignored', '--nocapture', 'blood::browser_takeover_agent'], {
      env: common, stdout: 'pipe', stderr: 'inherit',
    });
    let output = '';
    const reader = agent.stdout.getReader();
    while (!output.includes('Agent lease ready')) {
      const { done, value } = await reader.read();
      if (done) break;
      output += Buffer.from(value).toString();
    }
    assert.match(output, /Agent lease ready/, 'agent failed to acquire a lease on the embedded board');
    await run();
    assert.equal(await agent.exited, 0, 'desktop did not confirm the human replacement lease');
    assert.equal(pane.exitCode, null, 'embedded editor exited early');
  } finally {
    for (const child of [agent, pane]) {
      if (child && child.exitCode === null) {
        child.kill();
        await child.exited;
      }
    }
  }
}
