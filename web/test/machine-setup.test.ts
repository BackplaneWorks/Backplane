import { describe, expect, mock, test } from "bun:test";
mock.module("virtual:i18n", () => ({ CATALOGS: {} }));
const { setupRequest } = await import("../src/machine-setup");

describe("owner Machines action destinations", () => {
  test("manual pairing sends the typed address and fields", () => {
    const button = {action:"machine-pair", value:"", destination:"", label:"Pair"};
    const fields = {maddr:"  https://box.example.test  ", mcode:"fixture-code"};
    expect(setupRequest(button,fields)).toEqual({
      action:"machine-pair", value:"", destination:"https://box.example.test", fields,
    });
    expect(() => setupRequest(button,{maddr:"  "})).toThrow("destination");
  });
  test("retry uses the stamped address and fresh code from that row", () => {
    const address = "https://box.example.test";
    const button = {action:"machine-pair", value:address, destination:address, label:"Retry pairing"};
    expect(setupRequest(button,{fcode:"new-code"}).destination).toBe(address);
    expect(() => setupRequest({...button,destination:"wrong"},{})).toThrow("mismatch");
  });
  test("missing authority for a destination fails before dispatch", () => {
    expect(() => setupRequest({action:"machine-home", value:"back", label:"Move back"},{})).toThrow("destination");
    expect(() => setupRequest({action:"machine-pair", value:"", label:"Pair"},{maddr:"typed"})).toThrow("destination");
  });
});

test("setup status uses host provider and Cloud Hub phases", async () => {
  const { setupStatus } = await import("../src/machine-setup");
  expect(setupStatus({label:"GPU hub",vmId:"vm-1",phase:"connecting"})).toBe("Connecting");
  expect(setupStatus({label:"Google",provider:"google",phase:"verifying"})).toBe("Verifying");
  expect(setupStatus({label:"Codex",provider:"codex",phase:"device-code"})).toBe("Waiting for browser");
  expect(setupStatus({label:"Other setting",phase:"failed"})).toBe("");
});

test("Cloud controls and readiness fixes keep their offered destination", () => {
  for (const action of ["enterprise-vm-connect","enterprise-vm-disconnect","machine-signin-open"]) {
    const button = {action,value:"west",destination:"west",label:"Fix"};
    expect(setupRequest(button,{}).destination).toBe("west");
    expect(() => setupRequest({...button,destination:"east"},{})).toThrow("mismatch");
  }
});

test("active browser approval gets the single primary action", async () => {
  const { setupRows } = await import("../src/machine-setup");
  const button = (action: string) => ({label:action,action,value:"",on:true});
  const rows = [
    {label:"Sync",provider:"claude",scope:"synced",buttons:[button("machine-signin-sync")]},
    {label:"Claude",provider:"claude",scope:"machine",buttons:[button("machine-signin")]},
    {label:"Codex",provider:"codex",buttons:[button("open-url")]},
  ];
  expect(setupRows(rows).flatMap(r=>r.buttons?.filter(b=>b.on).map(b=>b.action)??[])).toEqual(["open-url"]);
  expect(setupRows(rows.slice(0,2))[0].buttons?.[0].on).toBe(true);
});
