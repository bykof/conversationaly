import { expect, mock, test } from 'bun:test';

const check = mock(async (_options: unknown): Promise<unknown> => null);
mock.module('@tauri-apps/plugin-updater', () => ({ check }));
const { checkForUpdates } = await import('../../src/services/updateService');

test('concurrent checks share the native update and later clicks check again', async () => {
  const update = { version: '1.5.1', downloadAndInstall: mock() };
  check.mockResolvedValueOnce(update);
  const first = checkForUpdates();
  const second = checkForUpdates();
  expect(await first).toBe(update);
  expect(await second).toBe(update);
  expect(check).toHaveBeenCalledTimes(1);
  expect(check.mock.calls[0][0]).toMatchObject({ headers: { 'Cache-Control': 'no-cache' } });
  expect(await checkForUpdates()).toBeNull();
  expect(check).toHaveBeenCalledTimes(2);
});

test('native string errors are visible and do not block retries', async () => {
  check.mockRejectedValueOnce('Connection refused');
  await expect(checkForUpdates()).rejects.toThrow('Connection refused');
  expect(await checkForUpdates()).toBeNull();
});
