import { useState } from 'react';
import { toast } from 'sonner';

import { Button } from '@/components/ui/button';
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import {
  settingsCardDescriptionClass,
  settingsCardTitleClass,
  settingsFieldLabelClass,
} from '@/components/workspace/shared';
import { useGithubConnect } from '@/lib/use-github';
import { openUrl } from '@/store';

/** GitHub sign-in: browser device flow, or a personal access token. Git stopped
 *  accepting passwords, so without this a push fails with a permission error. */
export function GithubCard() {
  const [ghToken, setGhToken] = useState('');
  const [showToken, setShowToken] = useState(false);
  const {
    status: gh,
    device,
    busy: ghBusy,
    startOauth,
    cancelOauth,
    connectToken,
    disconnect: disconnectGithub,
  } = useGithubConnect();

  const connectGithubToken = async () => {
    if (await connectToken(ghToken)) {
      setGhToken('');
      setShowToken(false);
    }
  };

  return (
    <Card>
      <CardHeader className="border-b">
        <CardTitle className={settingsCardTitleClass}>GitHub</CardTitle>
        <CardDescription className={settingsCardDescriptionClass}>
          Sign in so fetch and push can authenticate. GitHub stopped accepting passwords for git, so
          without this a push fails with a permission error.
        </CardDescription>
      </CardHeader>
      <CardContent className="space-y-4 pt-(--card-spacing)">
        {gh?.connected ? (
          <div className="flex flex-wrap items-center gap-3">
            {gh.avatar ? (
              <img src={gh.avatar} alt="" className="size-8 rounded-full border border-border" />
            ) : null}
            <div className="min-w-0 flex-1">
              <p className="truncate text-sm font-normal leading-relaxed">{gh.name || gh.login}</p>
              <p className="truncate text-xs text-muted-foreground sm:text-sm">
                {gh.login ? `@${gh.login}` : 'Connected'}
                {gh.method === 'token' ? ' · personal access token' : ' · browser sign-in'}
              </p>
            </div>
            <Button
              variant="outline"
              size="sm"
              disabled={ghBusy}
              onClick={() => void disconnectGithub()}
            >
              Disconnect
            </Button>
          </div>
        ) : device ? (
          <div className="flex flex-col gap-3">
            <div className="space-y-1">
              <Label className={settingsFieldLabelClass}>Enter this code in your browser</Label>
              <div className="flex flex-wrap items-center gap-2">
                <code className="rounded-lg border bg-muted px-3 py-2 font-mono text-sm tracking-[0.25em]">
                  {device.userCode}
                </code>
                <Button
                  variant="outline"
                  size="sm"
                  onClick={() =>
                    navigator.clipboard
                      .writeText(device.userCode)
                      .then(() => toast('Code copied'))
                      .catch(() => {})
                  }
                >
                  Copy code
                </Button>
                <Button
                  variant="outline"
                  size="sm"
                  onClick={() => void openUrl(device.verificationUri).catch(() => {})}
                >
                  Reopen browser
                </Button>
              </div>
            </div>
            <p className="text-sm text-muted-foreground">
              Waiting for you to approve OpenPrompt at {device.verificationUri} — this page updates
              itself once you do.
            </p>
            <div>
              <Button variant="ghost" size="sm" onClick={cancelOauth}>
                Cancel
              </Button>
            </div>
          </div>
        ) : (
          <div className="flex flex-col gap-3">
            <div className="flex flex-wrap items-center gap-2">
              <Button size="sm" disabled={ghBusy} onClick={() => void startOauth()}>
                {ghBusy ? 'Opening browser…' : 'Connect with GitHub'}
              </Button>
              <Button variant="ghost" size="sm" onClick={() => setShowToken(v => !v)}>
                {showToken ? 'Hide token option' : 'Use a token instead'}
              </Button>
            </div>
            <p className="text-sm text-muted-foreground">
              Opens github.com in your browser to approve OpenPrompt. Nothing to copy in — the token
              is stored only on this machine.
            </p>
            {showToken && (
              <div className="space-y-1.5 border-t pt-3">
                <Label htmlFor="gh-token" className={settingsFieldLabelClass}>
                  Personal access token
                </Label>
                <div className="flex flex-wrap items-center gap-2">
                  <Input
                    id="gh-token"
                    type="password"
                    autoComplete="off"
                    spellCheck={false}
                    placeholder="ghp_… or github_pat_…"
                    className="max-w-md flex-1"
                    value={ghToken}
                    onChange={e => setGhToken(e.target.value)}
                    onKeyDown={e => {
                      if (e.key === 'Enter') void connectGithubToken();
                    }}
                  />
                  <Button
                    variant="outline"
                    size="sm"
                    disabled={ghBusy || !ghToken.trim()}
                    onClick={() => void connectGithubToken()}
                  >
                    Save token
                  </Button>
                </div>
                <p className="text-xs text-muted-foreground">
                  Needs the <code className="text-xs">repo</code> scope — create one at{' '}
                  <a
                    href="https://github.com/settings/tokens"
                    target="_blank"
                    rel="noreferrer"
                    className="font-medium text-foreground underline-offset-4 hover:underline"
                  >
                    github.com/settings/tokens
                  </a>
                  .
                </p>
              </div>
            )}
          </div>
        )}
      </CardContent>
    </Card>
  );
}
