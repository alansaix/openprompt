import React from 'react';
import ReactDOM from 'react-dom/client';
import { getCurrentWebviewWindow } from '@tauri-apps/api/webviewWindow';

const root = document.getElementById('root') as HTMLElement;
const label = getCurrentWebviewWindow().label;

// Each window loads only its own screen. A static import here put the main app
// (and its syntax highlighter) into the notch and the Enhance popup as well.
if (label === 'notch') {
  document.documentElement.classList.add('notch-root');
  void import('./notch/notch-app').then(({ NotchApp }) => {
    ReactDOM.createRoot(root).render(
      <React.StrictMode>
        <NotchApp />
      </React.StrictMode>
    );
  });
} else if (label === 'enhance-popup') {
  void Promise.all([import('./enhance-popup'), import('next-themes')]).then(
    ([{ EnhancePopupShell }, { ThemeProvider }]) => {
      ReactDOM.createRoot(root).render(
        <React.StrictMode>
          <ThemeProvider attribute="class" defaultTheme="system" enableSystem>
            <EnhancePopupShell />
          </ThemeProvider>
        </React.StrictMode>
      );
    }
  );
} else {
  void Promise.all([
    import('./App'),
    import('next-themes'),
    import('@/components/ui/tooltip'),
    import('@/components/ui/sonner'),
  ]).then(([{ default: App }, { ThemeProvider }, { TooltipProvider }, { Toaster }]) => {
    ReactDOM.createRoot(root).render(
      <React.StrictMode>
        <ThemeProvider attribute="class" defaultTheme="system" enableSystem>
          <TooltipProvider>
            <App />
            <Toaster />
          </TooltipProvider>
        </ThemeProvider>
      </React.StrictMode>
    );
  });
}
