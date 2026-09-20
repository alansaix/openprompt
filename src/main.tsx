import React from 'react';
import ReactDOM from 'react-dom/client';
import { getCurrentWebviewWindow } from '@tauri-apps/api/webviewWindow';
import { ThemeProvider } from 'next-themes';
import { TooltipProvider } from '@/components/ui/tooltip';
import { Toaster } from '@/components/ui/sonner';
import App from './App';
import { EnhancePopupShell } from './enhance-popup';
import { NotchApp } from './notch/notch-app';

const root = document.getElementById('root') as HTMLElement;
const label = getCurrentWebviewWindow().label;
const isEnhancePopup = label === 'enhance-popup';
if (label === 'notch') document.documentElement.classList.add('notch-root');

// The usage notch draws its own fixed look - no theme, tooltips or toasts.
ReactDOM.createRoot(root).render(
  label === 'notch' ? (
    <React.StrictMode>
      <NotchApp />
    </React.StrictMode>
  ) : (
    <React.StrictMode>
      <ThemeProvider attribute="class" defaultTheme="system" enableSystem>
        <TooltipProvider>
          {isEnhancePopup ? <EnhancePopupShell /> : <App />}
          {!isEnhancePopup && <Toaster />}
        </TooltipProvider>
      </ThemeProvider>
    </React.StrictMode>
  )
);
