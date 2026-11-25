import { useEffect, useRef, type ButtonHTMLAttributes, type ReactNode } from "react";
import { isKey, t, tm } from "../i18n/index.ts";
import { RpcCallError } from "../state/rpc.ts";
import { RejectedError } from "../state/store.ts";

export function Button({
  variant = "secondary",
  className = "",
  ...props
}: ButtonHTMLAttributes<HTMLButtonElement> & { variant?: "primary" | "secondary" | "ghost" | "danger" }) {
  return <button {...props} className={`btn btn-${variant} ${className}`} />;
}

export function Spinner({ label }: { label?: string }) {
  return (
    <span className="spinner" role="status" aria-label={label ?? t("common.loading")}>
      <span />
    </span>
  );
}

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
  useEffect(() => {
    const dialog = ref.current;
    if (dialog && !dialog.open) dialog.showModal();
  }, []);
  return (
    <dialog
      ref={ref}
      className={`dialog ${wide ? "dialog-wide" : ""}`}
      onCancel={(e) => {
        e.preventDefault();
        onClose();
      }}
      onClick={(e) => {
        if (e.target === ref.current) onClose();
      }}
    >
      <div className="dialog-head">
        <h2>{title}</h2>
        <button className="icon-btn" onClick={onClose} aria-label={t("common.close")}>
          ×
        </button>
      </div>
      <div className="dialog-body">{children}</div>
    </dialog>
  );
}

export function ErrorNote({ error }: { error: string | null }) {
  if (!error) return null;
  return <p className="error-note">{error}</p>;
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
