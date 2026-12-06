import { cn } from '@/lib/utils';

/** The app's on/off switch. */
export function SwitchToggle({
  id,
  checked,
  onCheckedChange,
  disabled = false,
  small = false,
  label,
}: {
  id: string;
  checked: boolean;
  onCheckedChange: (checked: boolean) => void;
  disabled?: boolean;
  /** Its name for a screen reader, where no `<Label>` points at it. */
  label?: string;
  /** For menu rows, where the settings-page size crowds the line. */
  small?: boolean;
}) {
  return (
    <button
      id={id}
      type="button"
      role="switch"
      aria-label={label}
      aria-checked={checked}
      disabled={disabled}
      onClick={() => onCheckedChange(!checked)}
      className={cn(
        'relative inline-flex shrink-0 rounded-full border-2 border-transparent transition-colors outline-none focus-visible:ring-3 focus-visible:ring-ring/50 disabled:pointer-events-none disabled:opacity-50',
        small ? 'h-4 w-7' : 'h-5 w-9',
        checked ? 'bg-primary' : 'bg-input dark:bg-input/80'
      )}
    >
      <span
        className={cn(
          'pointer-events-none block rounded-full bg-background shadow-sm ring-1 ring-foreground/10 transition-transform',
          small ? 'size-3' : 'size-4',
          checked ? (small ? 'translate-x-3' : 'translate-x-4') : 'translate-x-0'
        )}
      />
    </button>
  );
}
