import { expect, mock, test } from 'bun:test';

const effects: Array<() => void> = [];
mock.module('react', () => ({
  useCallback: (fn: Function) => fn,
  useRef: (current: unknown) => ({ current }),
  useState: (value: boolean) => [value, () => {}],
  useEffect: (fn: () => void) => effects.push(fn),
}));

const invoke = mock(async (command: string) => command === 'is_diarizer_downloaded_command'
  ? true : { speaker_count: 1, unlabelled_count: 0 });
const success = mock(() => {});
mock.module('@tauri-apps/api/core', () => ({ invoke }));
mock.module('sonner', () => ({ toast: { success } }));

test('automatic labelling runs once across refreshes and only a manual run shows confirmation', async () => {
  const { useSpeakerLabelling } = await import('../../src/hooks/useSpeakerLabelling');
  const refresh = mock(() => {});
  const { labelSpeakers } = useSpeakerLabelling({
    meetingId: 'meeting', meetingFolderPath: 'folder', automatic: true, onComplete: refresh,
  });

  effects.forEach(effect => effect());
  await Bun.sleep(0);
  effects.at(-1)!();
  await Bun.sleep(0);
  expect(refresh).toHaveBeenCalledTimes(1);
  expect(success).not.toHaveBeenCalled();

  await labelSpeakers();
  expect(refresh).toHaveBeenCalledTimes(2);
  expect(success).toHaveBeenCalledTimes(1);
  expect(success).toHaveBeenCalledWith('Labelled 1 speaker.');
});
