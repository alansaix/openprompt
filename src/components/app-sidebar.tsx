import * as React from 'react';

import { NavDocuments } from '@/components/nav-documents';
import { NavMain } from '@/components/nav-main';
import {
  Sidebar,
  SidebarContent,
  SidebarFooter,
  SidebarGroup,
  SidebarGroupContent,
  SidebarHeader,
  SidebarMenu,
  SidebarMenuButton,
  SidebarMenuItem,
} from '@/components/ui/sidebar';
import { Settings2Icon } from 'lucide-react';
import type { Project } from '@/store';

export type View = 'prompts' | 'settings';

type AppSidebarProps = {
  view: View;
  onView: (v: View) => void;
  onCreate: (name: string) => void;
  projects: Project[];
  activeProjectId?: string | null;
  selected: string;
  onSelectProject: (id: string) => void;
  onActivate: (id: string) => void;
  onDelete: (id: string) => void;
  onRename: (id: string, name: string) => void;
  onSetPath: (id: string, path: string) => void;
} & React.ComponentProps<typeof Sidebar>;

export function AppSidebar({
  view,
  onView,
  onCreate,
  projects,
  activeProjectId,
  selected,
  onSelectProject,
  onActivate,
  onDelete,
  onRename,
  onSetPath,
  ...props
}: AppSidebarProps) {
  return (
    <Sidebar collapsible="offcanvas" {...props}>
      <SidebarHeader>
        <SidebarMenu>
          <SidebarMenuItem>
            <SidebarMenuButton
              className="data-[slot=sidebar-menu-button]:p-1.5! hover:bg-transparent hover:text-sidebar-foreground active:bg-transparent"
              onClick={() => {
                onSelectProject('all');
                onView('prompts');
              }}
            >
              <span className="text-base font-semibold tracking-tight">Promptory</span>
            </SidebarMenuButton>
          </SidebarMenuItem>
        </SidebarMenu>
      </SidebarHeader>
      <SidebarContent>
        <NavMain onCreate={onCreate} />
        <NavDocuments
          projects={projects}
          activeProjectId={activeProjectId}
          selected={view === 'prompts' ? selected : ''}
          onSelect={id => {
            onSelectProject(id);
            onView('prompts');
          }}
          onActivate={onActivate}
          onDelete={onDelete}
          onRename={onRename}
          onSetPath={onSetPath}
        />
      </SidebarContent>
      <SidebarFooter className="border-sidebar-border border-t">
        <SidebarGroup className="p-0">
          <SidebarGroupContent>
            <SidebarMenu>
              <SidebarMenuItem>
                <SidebarMenuButton
                  tooltip="Settings"
                  isActive={view === 'settings'}
                  onClick={() => onView('settings')}
                  className="mx-1 my-0.5"
                >
                  <Settings2Icon />
                  <span>Settings</span>
                </SidebarMenuButton>
              </SidebarMenuItem>
            </SidebarMenu>
          </SidebarGroupContent>
        </SidebarGroup>
      </SidebarFooter>
    </Sidebar>
  );
}
