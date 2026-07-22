import { createElement, type ElementType } from "react";

export type TokenLifecycleState = {
  status: string;
  expires_at?: string | null;
};

export function tokenIsUsable(token: TokenLifecycleState, now = Date.now()) {
  if (token.status !== "active") return false;
  if (!token.expires_at) return true;
  const expiry = new Date(token.expires_at).valueOf();
  return !Number.isNaN(expiry) && expiry > now;
}

export function nextAdminTokenAfterRotation(
  currentToken: string,
  result: { token: string; rotated_authenticated_token?: boolean },
) {
  return result.rotated_authenticated_token ? result.token : currentToken;
}

type PolicySaveProps = {
  loading: boolean;
  fetching: boolean;
  error: boolean;
  dirty: boolean;
  pending: boolean;
  authorityBlocked: boolean;
  onSave: () => void;
  ButtonComponent?: ElementType;
};

export function GovernancePolicySaveControl({
  loading,
  fetching,
  error,
  dirty,
  pending,
  authorityBlocked,
  onSave,
  ButtonComponent = "button",
}: PolicySaveProps) {
  const disabled = pending || authorityBlocked || loading || fetching || error || !dirty;
  return createElement(
    ButtonComponent,
    { type: "button", disabled, onClick: onSave },
    "Save policy",
  );
}

type TokenActionProps = {
  token: TokenLifecycleState;
  authorityBlocked: boolean;
  onRotate: () => void;
  onRevoke: () => void;
  ButtonComponent?: ElementType;
};

export function GovernanceTokenActions({
  token,
  authorityBlocked,
  onRotate,
  onRevoke,
  ButtonComponent = "button",
}: TokenActionProps) {
  const disabled = !tokenIsUsable(token) || authorityBlocked;
  const customButtonProps = ButtonComponent === "button" ? {} : { size: "sm" };
  return createElement(
    "div",
    { className: "flex gap-2" },
    createElement(
      ButtonComponent,
      { ...customButtonProps, variant: ButtonComponent === "button" ? undefined : "outline", type: "button", disabled, onClick: onRotate },
      "Rotate",
    ),
    createElement(
      ButtonComponent,
      { ...customButtonProps, variant: ButtonComponent === "button" ? undefined : "ghost", type: "button", disabled, onClick: onRevoke },
      "Revoke",
    ),
  );
}
