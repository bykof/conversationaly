import { expect, mock, test } from 'bun:test';
import { renderToStaticMarkup } from 'react-dom/server';

mock.module('@/contexts/RecordingStateContext', () => ({
  useRecordingState: () => ({ captureArmed: false }),
}));

// Render the timestamp tooltip inline.
const inline = ({ children }: { children: React.ReactNode }) => children;
mock.module('@/components/ui/tooltip', () => ({
  Tooltip: inline, TooltipTrigger: inline, TooltipContent: inline,
}));

test('legacy transcript rows show the time and text without scores', async () => {
  const { VirtualizedTranscriptView } = await import('../../src/components/VirtualizedTranscriptView');
  const segment = { id: 's', timestamp: 65, text: 'Example', confidence: 0 };
  const row = renderToStaticMarkup(<VirtualizedTranscriptView segments={[segment]} />);

  expect(row).toContain('01:05');
  expect(row).toContain('Position in recording');
  expect(row).toContain('Example');
  expect(row).not.toContain('0%');
});
