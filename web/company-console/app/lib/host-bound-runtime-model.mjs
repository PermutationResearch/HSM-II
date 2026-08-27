import { isStringValue } from "./runtime-value-predicates.mjs";

/** Return the exact immutable model identity carried by a host binding. */
export function hostBoundRuntimeModel(binding) {
  const effective = binding?.effective_model;
  if (!isStringValue(effective)) return null;
  const model = effective.trim();
  return model || null;
}
