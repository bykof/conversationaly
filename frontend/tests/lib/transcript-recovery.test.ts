import { expect, test } from 'bun:test';
import { restoreTranscripts } from '../../src/services/indexedDBService';

test('recovery orders mixed backup formats and keeps speakers and timing', () => {
  const row = { meetingId: 'm', timestamp: '12:00', storedAt: 1 };
  const recovered = restoreTranscripts([
    { ...row, id: 1, text: 'second', sequenceId: 1, speaker: '2' },
    { ...row, id: 2, text: 'first', sequence_id: 0, speaker: '1', audio_start_time: 0 },
  ]);
  expect(recovered.map(t => [t.sequence_id, t.text, t.speaker])).toEqual([
    [0, 'first', '1'], [1, 'second', '2'],
  ]);
  expect(recovered[0].audio_start_time).toBe(0);
});
