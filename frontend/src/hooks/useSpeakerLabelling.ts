import { useCallback, useEffect, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { toast } from 'sonner';

interface DiarizationResult {
  unlabelled_count: number;
  speaker_count: number;
}

interface Options {
  meetingId?: string;
  meetingFolderPath?: string | null;
  automatic: boolean;
  onComplete?: () => void | Promise<void>;
}

export function useSpeakerLabelling({ meetingId, meetingFolderPath, automatic, onComplete }: Options) {
  const [isLabelling, setIsLabelling] = useState(false);
  const started = useRef(false);
  const mounted = useRef(false);

  useEffect(() => {
    mounted.current = true;
    return () => { mounted.current = false; };
  }, []);

  const run = useCallback(async (manual: boolean) => {
    if (!meetingId || !meetingFolderPath || isLabelling) return;
    started.current = true;
    setIsLabelling(true);
    try {
      const downloaded = await invoke<boolean>('is_diarizer_downloaded_command');
      if (!mounted.current) return;
      if (!downloaded) {
        if (!manual) return;
        const sizeMb = await invoke<number>('diarizer_size_mb');
        toast.info(`Downloading the speaker model (${sizeMb} MB)…`);
        await invoke('download_diarizer_command');
        if (!mounted.current) return;
      }

      const { speaker_count, unlabelled_count } = await invoke<DiarizationResult>(
        'label_speakers_command', { meetingId, meetingFolderPath }
      );
      if (!mounted.current) return;
      await onComplete?.();
      if (!manual || !mounted.current) return;

      if (speaker_count === 0) {
        toast.info('No speakers were detected in this recording.');
      } else {
        const missed = unlabelled_count === 0 ? '' :
          ` ${unlabelled_count} ${unlabelled_count === 1 ? 'line remains' : 'lines remain'} unlabelled.`;
        toast.success(`Labelled ${speaker_count} speaker${speaker_count === 1 ? '' : 's'}.${missed}`);
      }
    } catch (error) {
      if (mounted.current) toast.error(String(error));
    } finally {
      if (mounted.current) setIsLabelling(false);
    }
  }, [meetingId, meetingFolderPath, isLabelling, onComplete]);

  useEffect(() => {
    // The toolbar is keyed by meeting. Refreshing its transcript must not start another pass.
    if (automatic && !started.current) void run(false);
  }, [automatic, run]);

  return { labelSpeakers: () => run(true), isLabelling };
}
