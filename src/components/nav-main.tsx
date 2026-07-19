import * as React from 'react';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import {
  SidebarGroup,
  SidebarGroupContent,
  SidebarGroupLabel,
  SidebarMenu,
  SidebarMenuItem,
} from '@/components/ui/sidebar';
import { CirclePlusIcon } from 'lucide-react';

/** Keep in sync with create_project max in src-tauri/src/commands.rs */
export const MAX_PROJECT_NAME_LEN = 40;

export function NavMain({ onCreate }: { onCreate: (name: string) => void }) {
  const [name, setName] = React.useState('');
  const create = () => {
    const trimmed = name.trim();
    if (!trimmed || trimmed.length > MAX_PROJECT_NAME_LEN) return;
    onCreate(trimmed);
    setName('');
  };
  return (
    <SidebarGroup>
      <SidebarGroupLabel>New project</SidebarGroupLabel>
      <SidebarGroupContent>
        <SidebarMenu>
          <SidebarMenuItem className="flex flex-col gap-1">
            <div className="flex items-center gap-2">
              <Input
                className="h-8"
                placeholder="Project name"
                value={name}
                maxLength={MAX_PROJECT_NAME_LEN}
                onChange={e => setName(e.target.value.slice(0, MAX_PROJECT_NAME_LEN))}
                onKeyDown={e => {
                  if (e.key === 'Enter') create();
                }}
              />
              <Button
                size="icon"
                className="size-8 shrink-0 group-data-[collapsible=icon]:opacity-0"
                onClick={create}
                disabled={!name.trim()}
              >
                <CirclePlusIcon />
                <span className="sr-only">Create project</span>
              </Button>
            </div>
            <p className="px-0.5 text-[11px] text-muted-foreground tabular-nums">
              {name.length}/{MAX_PROJECT_NAME_LEN}
            </p>
          </SidebarMenuItem>
        </SidebarMenu>
      </SidebarGroupContent>
    </SidebarGroup>
  );
}
