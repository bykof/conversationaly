'use client'

import React, { createContext, useContext } from 'react';
import { useUpdateCheck } from '@/hooks/useUpdateCheck';
import { UpdateDialog } from './UpdateDialog';

type UpdateCheckContextType = Pick<ReturnType<typeof useUpdateCheck>, 'isChecking' | 'checkNow'>;
const UpdateCheckContext = createContext<UpdateCheckContextType | undefined>(undefined);

export function UpdateCheckProvider({ children }: { children: React.ReactNode }) {
  const { update, open, setOpen, isChecking, checkNow } = useUpdateCheck();
  return (
    <UpdateCheckContext.Provider value={{ isChecking, checkNow }}>
      {children}
      {update && open && <UpdateDialog updateInfo={update} onOpenChange={setOpen} />}
    </UpdateCheckContext.Provider>
  );
}

export function useUpdateCheckContext() {
  const context = useContext(UpdateCheckContext);
  if (!context) throw new Error('useUpdateCheckContext must be used within UpdateCheckProvider');
  return context;
}
