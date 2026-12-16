import { useCallback, useEffect, useRef, useState } from 'react';
import type { Update } from '@tauri-apps/plugin-updater';
import { toast } from 'sonner';
import { checkForUpdates } from '@/services/updateService';
import { showUpdateNotification } from '@/components/UpdateNotification';

const CHECK_TOAST = 'update-check';

export function useUpdateCheck() {
  const [update, setUpdate] = useState<Update | null>(null);
  const [open, setOpen] = useState(false);
  const [isChecking, setIsChecking] = useState(false);
  const manual = useRef(false);

  const checkNow = useCallback(async () => {
    if (open || isChecking) return;
    manual.current = true;
    setIsChecking(true);
    toast.dismiss('update-available');
    toast.loading('Checking for updates…', { id: CHECK_TOAST });
    try {
      const result = await checkForUpdates();
      setUpdate(result);
      if (result) {
        toast.dismiss(CHECK_TOAST);
        setOpen(true);
      } else {
        toast.success('You are on the latest version', { id: CHECK_TOAST });
      }
    } catch (error) {
      toast.error('Could not check for updates', {
        id: CHECK_TOAST,
        description: error instanceof Error ? error.message : String(error),
      });
    } finally {
      setIsChecking(false);
    }
  }, [open, isChecking]);

  useEffect(() => {
    const timer = setTimeout(async () => {
      if (manual.current) return;
      try {
        const result = await checkForUpdates();
        // A manual check takes over feedback if it joined this request.
        if (result && !manual.current) {
          setUpdate(result);
          showUpdateNotification(result, () => setOpen(true));
        }
      } catch (error) {
        console.error('Startup update check failed:', error);
      }
    }, 2000);
    return () => clearTimeout(timer);
  }, []);

  useEffect(() => () => {
    if (update) void update.close().catch(console.error);
  }, [update]);

  useEffect(() => {
    window.addEventListener('check-updates-from-tray', checkNow);
    return () => window.removeEventListener('check-updates-from-tray', checkNow);
  }, [checkNow]);

  return { update, open, setOpen, isChecking, checkNow };
}
