import { check, type Update } from '@tauri-apps/plugin-updater';

let pending: Promise<Update | null> | undefined;

// A click during the startup check should receive the same installable resource.
export function checkForUpdates() {
  pending ??= check({ headers: { 'Cache-Control': 'no-cache' }, timeout: 30_000 })
    .catch((error: unknown) => {
      throw error instanceof Error ? error : new Error(String(error));
    })
    .finally(() => { pending = undefined; });
  return pending;
}
