import * as React from 'react';
import { Button } from '@/components/ui/button';
import { CirclePlusIcon } from 'lucide-react';
import { CreateProjectDialog } from '@/components/create-project-dialog';

/** Legacy sidebar entry - create project only. Main UI uses ProjectPicker instead. */
export function NavMain({ onCreate }: { onCreate: (name: string, folders: string[]) => void }) {
  const [open, setOpen] = React.useState(false);
  return (
    <>
      <Button className="h-10 w-full justify-start" onClick={() => setOpen(true)}>
        <CirclePlusIcon />
        Create project
      </Button>
      <CreateProjectDialog open={open} onOpenChange={setOpen} onCreate={onCreate} />
    </>
  );
}

export { MAX_PROJECT_FOLDERS, MAX_PROJECT_NAME_LEN } from '@/components/create-project-dialog';
