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

export function NavMain({ onCreate }: { onCreate: (name: string) => void }) {
  const [name, setName] = React.useState('');
  const create = () => {
    if (!name.trim()) return;
    onCreate(name);
    setName('');
  };
  return (
    <SidebarGroup>
      <SidebarGroupLabel>New project</SidebarGroupLabel>
      <SidebarGroupContent>
        <SidebarMenu>
          <SidebarMenuItem className="flex items-center gap-2">
            <Input
              className="h-8"
              placeholder="Project name"
              value={name}
              onChange={e => setName(e.target.value)}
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
          </SidebarMenuItem>
        </SidebarMenu>
      </SidebarGroupContent>
    </SidebarGroup>
  );
}
