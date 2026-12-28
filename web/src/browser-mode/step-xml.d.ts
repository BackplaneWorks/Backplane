export function stageStepXml(
  bytes: Uint8Array,
  path: string,
  prefix: string,
  stage: (temp: string, file: string) => Promise<void>,
  warn?: (message: string) => void,
): Promise<Uint8Array>;
