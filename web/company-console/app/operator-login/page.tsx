import OperatorLoginForm from "./OperatorLoginForm";
import { localDeviceLoginAvailable } from "@/app/lib/operator-session-policy";

export const dynamic = "force-dynamic";

export default function OperatorLoginPage() {
  return <OperatorLoginForm localLoginAvailable={localDeviceLoginAvailable(process.env)} keyLoginAvailable={Boolean(process.env.OPERATOR_SECRET?.trim())} />;
}
