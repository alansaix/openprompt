import { ExternalLinkIcon } from 'lucide-react';

import { Button } from '@/components/ui/button';
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card';
import {
  settingsCardDescriptionClass,
  settingsCardTitleClass,
} from '@/components/workspace/shared';
import { LEGAL_UPDATED, PRIVACY_URL, TERMS_URL } from '@/lib/legal';
import { openUrl } from '@/store';

/**
 * Where the policy lives, not the policy itself.
 *
 * The full documents are on the website, which is the copy that is kept current
 * and the one anyone can link to. Reprinting several screens of them in a
 * Settings page nobody scrolls served neither - so this is two links and the
 * date they were last changed.
 *
 * The acceptance step in onboarding still states the limitations up front; that
 * is where the text has to be read, not here.
 */
export function LegalView() {
  return (
    <Card>
      <CardHeader className="border-b">
        <CardTitle className={settingsCardTitleClass}>Privacy &amp; Terms</CardTitle>
        <p className={settingsCardDescriptionClass}>
          Your work stays on this machine, and we do not sell your data. Last updated{' '}
          {new Date(LEGAL_UPDATED).toLocaleDateString()}.
        </p>
      </CardHeader>
      <CardContent className="flex flex-wrap gap-2 pt-(--card-spacing)">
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
      </CardContent>
    </Card>
  );
}
