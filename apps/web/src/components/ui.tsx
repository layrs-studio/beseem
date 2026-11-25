import { useEffect, useId, useLayoutEffect, useRef, useState, type ButtonHTMLAttributes, type ReactNode } from "react";
import { isKey, t, tm } from "../i18n/index.ts";
import { RpcCallError } from "../state/rpc.ts";
import { RejectedError } from "../state/store.ts";
import { Icon, type IconName } from "./icons.tsx";

export function Button({
  variant = "secondary",
  size,
  icon,
  className = "",
  children,
  ...props
}: ButtonHTMLAttributes<HTMLButtonElement> & {
  variant?: "primary" | "secondary" | "ghost" | "danger";
  size?: "sm" | "lg";
  icon?: IconName;
}) {
  return (
    <button {...props} className={`btn btn-${variant} ${size ? `btn-${size}` : ""} ${className}`}>
      {icon && <Icon name={icon} size={size === "lg" ? 18 : 15} />}
      {children}
    </button>
  );
}

export function IconButton({
  icon,
  label,
  className = "",
  ...props
}: ButtonHTMLAttributes<HTMLButtonElement> & { icon: IconName; label: string }) {
  return (
    <button {...props} className={`icon-btn ${className}`} aria-label={label} title={label}>
      <Icon name={icon} />
    </button>
  );
}

export function Spinner({ label }: { label?: string }) {
  return (
    <span className="spinner" role="status" aria-label={label ?? t("common.loading")}>
      <span />
    </span>
  );
}

/** Three dots that breathe: the AI is working. */
export function Thinking() {
  return (
    <span className="thinking" aria-hidden="true">
      <i />
      <i />
      <i />
    </span>
  );
}

const CLOSE_MS = 160;

export function Dialog({
  title,
  onClose,
  children,
  wide,
}: {
  title: string;
  onClose: () => void;
  children: ReactNode;
  wide?: boolean;
}) {
  const ref = useRef<HTMLDialogElement>(null);
  const [closing, setClosing] = useState(false);
  useEffect(() => {
    const dialog = ref.current;
    if (dialog && !dialog.open) dialog.showModal();
  }, []);
  // Plays the closing animation, then lets the parent remove the dialog.
  const close = () => {
    if (closing) return;
    setClosing(true);
    setTimeout(onClose, CLOSE_MS);
  };
  return (
    <dialog
      ref={ref}
      className={`dialog ${wide ? "dialog-wide" : ""} ${closing ? "closing" : ""}`}
      onCancel={(e) => {
        e.preventDefault();
        close();
      }}
      onMouseDown={(e) => {
        if (e.target === ref.current) close();
      }}
    >
      <div className="dialog-head">
        <h2>{title}</h2>
        <IconButton icon="x" label={t("common.close")} onClick={close} />
      </div>
      <div className="dialog-body">{children}</div>
    </dialog>
  );
}

export function ErrorNote({ error }: { error: string | null }) {
  if (!error) return null;
  return <p className="error-note">{error}</p>;
}

export interface SelectOption {
  value: string;
  label: string;
  hint?: string;
  group?: string;
}

/**
 * A dropdown that matches the app (native selects cannot be styled): grouped options
 * with a hint line, keyboard navigation, closes on Escape or a click outside.
 */
export function Select({
  value,
  options,
  onChange,
  label,
  icon,
  compact,
  up,
  className = "",
}: {
  value: string;
  options: SelectOption[];
  onChange: (value: string) => void;
  label: string;
  icon?: IconName;
  compact?: boolean;
  /** Opens above the button (for controls at the bottom of the screen). */
  up?: boolean;
  className?: string;
}) {
  const [open, setOpen] = useState(false);
  const [active, setActive] = useState(0);
  const root = useRef<HTMLDivElement>(null);
  const list = useRef<HTMLUListElement>(null);
  const id = useId();
  const current = options.find((o) => o.value === value);

  useEffect(() => {
    if (!open) return;
    const onDown = (e: MouseEvent) => {
      if (!root.current?.contains(e.target as Node)) setOpen(false);
    };
    window.addEventListener("mousedown", onDown);
    return () => window.removeEventListener("mousedown", onDown);
  }, [open]);

  useLayoutEffect(() => {
    if (open) list.current?.querySelector<HTMLElement>(`[data-index="${active}"]`)?.scrollIntoView({ block: "nearest" });
  }, [open, active]);

  const openList = () => {
    setActive(Math.max(0, options.findIndex((o) => o.value === value)));
    setOpen(true);
  };
  const choose = (index: number) => {
    const option = options[index];
    if (option) onChange(option.value);
    setOpen(false);
  };

  let lastGroup: string | undefined;
  return (
    <div className={`select ${compact ? "compact" : ""} ${className}`} ref={root}>
      <button
        type="button"
        className="select-button"
        aria-haspopup="listbox"
        aria-expanded={open}
        aria-controls={id}
        aria-label={label}
        title={current ? `${current.label}${current.hint ? ` — ${current.hint}` : ""}` : label}
        onClick={() => (open ? setOpen(false) : openList())}
        onKeyDown={(e) => {
          if (!open && (e.key === "ArrowDown" || e.key === "ArrowUp")) {
            e.preventDefault();
            openList();
            return;
          }
          if (!open) return;
          if (e.key === "Escape") {
            e.preventDefault();
            setOpen(false);
          } else if (e.key === "ArrowDown") {
            e.preventDefault();
            setActive((a) => Math.min(options.length - 1, a + 1));
          } else if (e.key === "ArrowUp") {
            e.preventDefault();
            setActive((a) => Math.max(0, a - 1));
          } else if (e.key === "Enter") {
            e.preventDefault();
            choose(active);
          }
        }}
      >
        {icon && <Icon name={icon} size={14} />}
        <span className="select-value">{current?.label ?? label}</span>
        <Icon name="chevronDown" size={14} className="icon select-chevron" />
      </button>
      {open && (
        <ul className={`select-list ${up ? "up" : ""}`} role="listbox" id={id} ref={list}>
          {options.map((option, index) => {
            const header = option.group && option.group !== lastGroup ? option.group : null;
            lastGroup = option.group;
            return (
              <li key={`${option.group ?? ""}:${option.value}`} role="presentation">
                {header && <div className="select-group">{header}</div>}
                <div
                  role="option"
                  aria-selected={option.value === value}
                  data-index={index}
                  className={`select-option ${index === active ? "active" : ""} ${option.value === value ? "selected" : ""}`}
                  onMouseEnter={() => setActive(index)}
                  onMouseDown={(e) => e.preventDefault()}
                  onClick={() => choose(index)}
                >
                  <span className="select-option-text">
                    <span>{option.label}</span>
                    {option.hint && <span className="select-hint">{option.hint}</span>}
                  </span>
                  {option.value === value && <Icon name="check" size={14} />}
                </div>
              </li>
            );
          })}
        </ul>
      )}
    </div>
  );
}

/** Segmented tabs with an animated indicator. */
export function Tabs<T extends string>({ tabs, value, onChange }: { tabs: { id: T; label: string }[]; value: T; onChange: (id: T) => void }) {
  return (
    <div className="tabs" role="tablist">
      {tabs.map((tab) => (
        <button key={tab.id} role="tab" aria-selected={tab.id === value} className={`tab ${tab.id === value ? "active" : ""}`} onClick={() => onChange(tab.id)}>
          {tab.label}
        </button>
      ))}
    </div>
  );
}

/** Text for the user from any error: refused commands and socket errors are translated. */
export function errorMessage(e: unknown): string {
  if (e instanceof RejectedError) return tm(e.reason);
  if (e instanceof RpcCallError) {
    const key = `rpc.${e.code}`;
    return isKey(key) ? t(key) : e.message;
  }
  return e instanceof Error ? e.message : String(e);
}
