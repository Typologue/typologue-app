import {engine, type ImportedResource} from "./bridge";

const storageKey = "pending-resource-import-v1";

export interface PendingResourceImport {
  token: string;
  filename: string;
  sourceBytes: number;
  deleteOriginal: boolean;
}

export function readPendingResourceImport(): PendingResourceImport | undefined {
  try {
    const stored = localStorage.getItem(storageKey);
    if (!stored) return;
    const value: Partial<PendingResourceImport> | null = JSON.parse(stored);
    if (typeof value?.token === "string" && value.token &&
        typeof value.filename === "string" && value.filename &&
        typeof value.sourceBytes === "number" && Number.isSafeInteger(value.sourceBytes) && value.sourceBytes >= 0 &&
        typeof value.deleteOriginal === "boolean") {
      return {token: value.token, filename: value.filename, sourceBytes: value.sourceBytes, deleteOriginal: value.deleteOriginal};
    }
  } catch (failure) {
    console.error(failure);
  }
}

export function rememberResourceImport(pending: PendingResourceImport) {
  try {
    localStorage.setItem(storageKey, JSON.stringify(pending));
  } catch (failure) {
    console.error(failure);
  }
}

export function clearResourceImport(token: string) {
  try {
    if (readPendingResourceImport()?.token === token) localStorage.removeItem(storageKey);
  } catch (failure) {
    console.error(failure);
  }
}

export async function recoverResourceImport(
  pending: PendingResourceImport, current: () => boolean, retryBusy = false,
): Promise<ImportedResource | undefined> {
  const stillPending = () => current() && readPendingResourceImport()?.token === pending.token;
  const attempts = retryBusy ? 120 : 1;
  for (let attempt = 0; attempt < attempts && stillPending(); attempt++) {
    try {
      const result = await engine.resourceImportResult(pending.token);
      if (!stillPending()) return;
      if (result === null) clearResourceImport(pending.token);
      return result ?? undefined;
    } catch (failure) {
      if (typeof failure !== "object" || failure === null || !("code" in failure) || failure.code !== "busy") {
        console.error(failure);
        return;
      }
      if (attempt + 1 < attempts && stillPending()) await new Promise(resolve => setTimeout(resolve, 1000));
    }
  }
}
