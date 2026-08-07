import { redirect } from "next/navigation";

/**
 * The front door is the four-step loop, not the classic console.
 *
 * `/` used to serve the legacy dashboard — Dashboard / Inbox / Tasks /
 * Marketplace / Playbooks — which is a generic agent list that says nothing
 * about what Company OS actually does. Two pages lived there against 56 under
 * `/workspace`, and the legacy page itself carried a banner telling people to
 * go to `/workspace` instead. Anyone opening the console for the first time
 * judged the product by the one surface that does not describe it.
 *
 * `/workspace` states the thesis directly — chat becomes a task, a task earns
 * approval, and every run leaves a receipt — and its nav is the contract-tested
 * four-step loop (docs/company-os/CONSOLE_IA_LOOP.md, guarded by
 * scripts/vocabulary-diet-contract.test.mjs).
 *
 * The classic console is not deleted. It moved to `/classic`, and the workspace
 * sidebar still links to it.
 */
export default function RootPage() {
  redirect("/workspace");
}
