import { runtimeText } from "./i18n/index.js";

export function errorMessage(error) {
  return runtimeText(String(error?.message ?? error).replace(/^Error invoking remote method 'alyp': (?:\w*Error: )?/, ""));
}
