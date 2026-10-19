import * as React from 'react';
import { listen } from '@tauri-apps/api/event';

import { Button } from '@/components/ui/button';
import { ACCOUNT_EVENT, accountState, openUrl, type AccountState } from '@/store';

/** Marketing plans section on the website. */
const PLANS_URL = 'https://openprompt.tech/pricing';

/** Top-right upgrade chip. Hidden on Pro and Team. */
export function GetProButton() {
  const [free, setFree] = React.useState(false);

  React.useEffect(() => {
    const apply = (a: AccountState) => setFree(a.tier === 'free');
    accountState(false)
      .then(apply)
      .catch(() => {});
    const un = listen<AccountState>(ACCOUNT_EVENT, e => apply(e.payload));
    return () => {
      void un.then(f => f());
    };
  }, []);

  if (!free) return null;

  return (
    <Button
      size="sm"
      className="h-7 shrink-0 px-2.5 text-sm"
      onClick={() => void openUrl(PLANS_URL).catch(() => {})}
    >
      Get Pro
    </Button>
  );
}
