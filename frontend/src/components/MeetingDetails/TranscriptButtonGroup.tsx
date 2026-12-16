"use client";

import { useState } from 'react';
import { Button } from '@/components/ui/button';
import { ButtonGroup } from '@/components/ui/button-group';
import { cn } from '@/lib/utils';
import { Copy, FolderOpen, Loader2, RefreshCw, Users } from 'lucide-react';
import { RetranscribeDialog } from './RetranscribeDialog';
import { useSpeakerLabelling } from '@/hooks/useSpeakerLabelling';

interface TranscriptButtonGroupProps {
  transcriptCount: number;
  onCopyTranscript: () => void;
  onOpenMeetingFolder: () => Promise<void>;
  meetingId?: string;
  meetingFolderPath?: string | null;
  onRefetchTranscripts?: () => Promise<void>;
  autoLabelSpeakers: boolean;
}

export function TranscriptButtonGroup({
  transcriptCount,
  onCopyTranscript,
  onOpenMeetingFolder,
  meetingId,
  meetingFolderPath,
  onRefetchTranscripts,
  autoLabelSpeakers,
}: TranscriptButtonGroupProps) {
  const [showRetranscribeDialog, setShowRetranscribeDialog] = useState(false);

  const { labelSpeakers, isLabelling } = useSpeakerLabelling({
    meetingId,
    meetingFolderPath,
    onComplete: onRefetchTranscripts,
    automatic: autoLabelSpeakers && transcriptCount > 0,
  });

  const hasRecording = meetingId && meetingFolderPath;
  const labelClass = hasRecording
    ? 'sr-only @min-[19rem]:not-sr-only'
    : 'sr-only @min-[14rem]:not-sr-only';

  return (
    <div className="@container flex w-full justify-center">
      <ButtonGroup
        aria-label="Transcript actions"
        className={cn(
          '@max-[10rem]:grid @max-[10rem]:grid-cols-2 @max-[10rem]:gap-1',
          '@max-[10rem]:[&>button]:rounded-md! @max-[10rem]:[&>button]:border!',
          hasRecording && '@min-[19rem]:@max-[27rem]:[&_svg]:hidden @min-[19rem]:@max-[27rem]:[&>button]:px-1.5',
        )}
      >
        <Button
          variant="outline"
          size="sm"
          onClick={onCopyTranscript}
          disabled={transcriptCount === 0}
          title={transcriptCount === 0 ? 'No transcript available' : 'Copy Transcript'}
        >
          <Copy />
          <span className={labelClass}>Copy</span>
        </Button>

        <Button
          size="sm"
          variant="outline"
          onClick={onOpenMeetingFolder}
          title="Open Recording Folder"
        >
          <FolderOpen size={18} />
          <span className={labelClass}>Recording</span>
        </Button>

        {hasRecording && (
          <Button
            size="sm"
            variant="outline"
            onClick={() => setShowRetranscribeDialog(true)}
            disabled={isLabelling}
            title="Retranscribe recording"
          >
            <RefreshCw size={18} />
            <span className={labelClass}>Retranscribe</span>
          </Button>
        )}

        {hasRecording && (
          <Button
            size="sm"
            variant="outline"
            onClick={labelSpeakers}
            aria-busy={isLabelling}
            disabled={isLabelling || transcriptCount === 0}
            title={
              transcriptCount === 0
                ? 'No transcript to label'
                : 'Detect who spoke and label the transcript'
            }
          >
            {isLabelling ? (
              <Loader2 className="motion-safe:animate-spin" size={18} />
            ) : (
              <Users size={18} />
            )}
            <span className={labelClass}>{isLabelling ? 'Labelling…' : 'Speakers'}</span>
          </Button>
        )}
      </ButtonGroup>

      {hasRecording && (
        <RetranscribeDialog
          open={showRetranscribeDialog}
          onOpenChange={setShowRetranscribeDialog}
          meetingId={meetingId}
          meetingFolderPath={meetingFolderPath}
          onComplete={onRefetchTranscripts}
        />
      )}
    </div>
  );
}
