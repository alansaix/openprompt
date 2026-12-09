import * as React from 'react';

import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from '@/components/ui/alert-dialog';

/** A step that deletes or removes something, asked before it runs. */
export type ConfirmAsk = {
  title: string;
  /** What goes, and what stays. Plain text: it is rendered inside a paragraph. */
  description: string;
  /** The button that does it, e.g. "Delete batch". */
  action: string;
  onConfirm: () => void;
};

/**
 * Ask once before a delete or remove:
 * `const [confirmDialog, confirm] = useConfirm()`, render `confirmDialog`,
 * then `confirm({ title, description, action, onConfirm })`.
 */
export function useConfirm() {
  const [open, setOpen] = React.useState(false);
  // Kept after closing, so the text stays put while the dialog fades out.
  const [ask, setAsk] = React.useState<ConfirmAsk | null>(null);
  const confirm = React.useCallback((next: ConfirmAsk) => {
    setAsk(next);
    setOpen(true);
  }, []);
  const dialog = (
    <AlertDialog open={open} onOpenChange={setOpen}>
      <AlertDialogContent className="data-[size=default]:sm:max-w-md">
        <AlertDialogHeader>
          <AlertDialogTitle>{ask?.title}</AlertDialogTitle>
          <AlertDialogDescription>{ask?.description}</AlertDialogDescription>
        </AlertDialogHeader>
        <AlertDialogFooter>
          <AlertDialogCancel className="h-9">Cancel</AlertDialogCancel>
          <AlertDialogAction
            className="h-9"
            variant="destructive"
            onClick={() => {
              setOpen(false);
              ask?.onConfirm();
            }}
          >
            {ask?.action}
          </AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
  return [dialog, confirm] as const;
}
