import { ExternalLinkIcon } from 'lucide-react';

import { Button } from '@/components/ui/button';
import { SettingsSection } from '@/components/workspace/shared';
import { LEGAL_UPDATED, PRIVACY_URL, TERMS_URL } from '@/lib/legal';
import { openUrl } from '@/store';

/** Settings links to Privacy & Terms on the website — not inlined here. */
export function LegalView() {
  return (
    <SettingsSection
      title="Privacy & Terms"
      description={
        <>
          Your work stays on this machine, and we do not sell your data. Last updated{' '}
          {new Date(LEGAL_UPDATED).toLocaleDateString()}.
        </>
      }
    >
      <div className="flex flex-wrap gap-2">
        <Button
          size="sm"
          variant="outline"
          className="gap-1.5"
          onClick={() => void openUrl(PRIVACY_URL).catch(() => {})}
        >
          Privacy Policy
          <ExternalLinkIcon className="size-3.5" />
        </Button>
        <Button
          size="sm"
          variant="outline"
          className="gap-1.5"
          onClick={() => void openUrl(TERMS_URL).catch(() => {})}
        >
          Terms of Service
          <ExternalLinkIcon className="size-3.5" />
        </Button>
      </div>
    </SettingsSection>
  );
}
