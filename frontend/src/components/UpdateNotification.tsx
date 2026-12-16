import React from 'react';
import { Download } from 'lucide-react';
import { toast } from 'sonner';
import type { Update } from '@tauri-apps/plugin-updater';

export function showUpdateNotification(updateInfo: Update, onUpdateClick: () => void) {
  toast('Update available', {
    id: 'update-available',
    description: `Version ${updateInfo.version} is ready to install.`,
    icon: <Download className="h-4 w-4" />,
    duration: 10000,
    action: {
      label: 'View details',
      onClick: onUpdateClick,
    },
  });
}
