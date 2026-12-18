// EDITOR_SHOTS=1 bun test/web/sidebar-dense-shots.mjs <hub> web/dist test/web/editor.seed.py <out>
import assert from "node:assert/strict";
export async function pasteCaptures(count = 3) {
    const transfer = new DataTransfer();
    for (const [w,h] of [[3840,400],[1170,2532],[3840,2160]].slice(0,count)) {
      const canvas = document.createElement("canvas");
      canvas.width = w; canvas.height = h;
      const ctx = canvas.getContext("2d");
      ctx.fillStyle = "#101e2e"; ctx.fillRect(0,0,w,h);
      ctx.lineWidth = 2; ctx.strokeStyle = "#324c65";
      const step = Math.min(w,h) / 8;
      for(let x=0;x<w;x+=step) for(let y=0;y<h;y+=step)ctx.strokeRect(x,y,step,step);
      ctx.font = Math.ceil(step * .48) + "px monospace"; ctx.fillStyle="#d9e2ec"; ctx.fillText("CH 2   5 V/div   2 µs/div",step,step);
      for (const [j,color] of ["#6de6c9","#ffc264"].entries()) {
        ctx.beginPath();ctx.strokeStyle=color;ctx.lineWidth=Math.max(5,step/18);
        for(let x=0;x<w;x++){
          const v=(x/w*6)%1;
          const baseline = h > w ? .15+j*.16 : .34+j*.36;
          ctx.lineTo(x,h*(baseline + (h > w ? .045 : .12)*Math.tanh(8*Math.sin(v*6.28))));
        }
        ctx.stroke();
      }
      transfer.items.add(new File([await new Promise(r=>canvas.toBlob(r))],w+"x"+h+".png",{type:"image/png"}));
    }
    window.clip = transfer;
    document.querySelector('[data-testid="composer-input"]').dispatchEvent(new ClipboardEvent("paste",{clipboardData:transfer,bubbles:true,cancelable:true}));
}

export async function captureEditor(page, out, enableEditor) {
  page.setDefaultTimeout(7000);
  const shot = async name => {
    await page.waitForTimeout(350);
    await page.screenshot({path:out+"/"+name+".png"});
  };
  const select = async title => page.getByTestId("sidebar-list").getByText(title,{exact:true}).first().click();
  await select("ADC input noise");
  const input = page.getByTestId("composer-input");
  await input.click();
  await page.keyboard.insertText("Compare the overshoot at 12 µs with channel 2. ");
  await page.evaluate(pasteCaptures);
  const pics = page.locator(".bp-image-preview");
  await pics.nth(2).waitFor();
  await pics.first().hover();
  await shot("composer");
  assert.equal(await page.locator(".bp-attach-step:visible").count(),0);
  await page.locator(".bp-tool-fold-head").first().click();
  await shot("tool-and-link");
  await pics.first().click();
  await shot("preview-wide");
  await page.keyboard.press("ArrowRight");
  await shot("preview-tall");
  const download = page.waitForEvent("download");
  await page.getByRole("button",{name:"Save image as…"}).click();
  assert.equal((await download).suggestedFilename(),await page.locator(".bp-image-stage img").getAttribute("alt"));
  await page.keyboard.press("Escape");
  await page.getByTestId("crumb-project").click();
  await shot("project");
  const pickThread = title => page.getByTestId("project-home").getByText(title, {exact:true}).first().click();
  await pickThread("Clock tree");
  await pics.first().waitFor({state:"detached"});
  await shot("other");
  await page.getByTestId("crumb-project").click();
  await pickThread("ADC input noise");
  await pics.nth(2).waitFor();
  await shot("restore");
  await page.getByTestId("rail-diff").click();
  await shot("diff");
  const open = page.locator(".bp-diff-file-head .bp-open-editor").first();
  await open.waitFor();
  assert.match(await open.innerText(), /:2:1/);
  await open.click();
  await page.locator(".bp-editor-notice.is-error").waitFor();
  await shot("failure");
  await enableEditor();
  await open.click();
  await page.getByText("Opened capture.rs:2 in Zed on host desktop", {exact:true}).waitFor();
  await shot("success");
  await page.evaluate(pasteCaptures,3);
  await page.evaluate(pasteCaptures,2);
  await pics.nth(7).waitFor();
  assert.equal(await pics.count(),8);
  assert.equal(await page.locator(".bp-limit-notice").count(),0);
  await page.locator(".bp-editor-notice").waitFor({state:"detached"});
  await shot("eight");
  assert.equal(await page.locator(".bp-attach-step:visible").count(),2);
  await page.evaluate(pasteCaptures,1);
  await page.locator(".bp-limit-notice").waitFor();
  assert.equal(await pics.count(),8);
  await shot("limit");
  await page.locator(".bp-limit-notice").waitFor({state:"detached"});
  await page.locator(".bp-attach-rm").nth(1).click();
  assert.equal(await pics.count(),7);
  await shot("removed");
  await page.getByTestId("rail-files").click();
  const files = page.getByTestId("files-list");
  await files.getByText("src", {exact:true}).first().click();
  await files.getByText("capture.rs", {exact:true}).first().hover();
  await shot("tree");
  await page.getByTestId("settings-btn").click();
  await page.getByTestId("settings-editor-host").waitFor();
  await shot("settings");
  await page.getByTestId("settings-editor-local").click();
  await page.getByTestId("settings-local-editor-zed").waitFor();
  await shot("local");
}
