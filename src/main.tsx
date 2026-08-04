import React from 'react';
import ReactDOM from 'react-dom/client';
import { getCurrentWebviewWindow } from '@tauri-apps/api/webviewWindow';
import { ThemeProvider } from 'next-themes';
import { TooltipProvider } from '@/components/ui/tooltip';
import { Toaster } from '@/components/ui/sonner';
import App from './App';
import { EnhancePopupShell } from './enhance-popup';

const root = document.getElementById('root') as HTMLElement;
const isEnhancePopup = getCurrentWebviewWindow().label === 'enhance-popup';

ReactDOM.createRoot(root).render(
  <React.StrictMode>
    <ThemeProvider attribute="class" defaultTheme="system" enableSystem>
      <TooltipProvider>
        {isEnhancePopup ? <EnhancePopupShell /> : <App />}
        {!isEnhancePopup && <Toaster />}
      </TooltipProvider>
    </ThemeProvider>
  </React.StrictMode>
);
