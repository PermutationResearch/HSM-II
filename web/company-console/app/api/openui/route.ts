import { isRecordValue, isJsonValue } from "@/app/lib/json-value";
import { NextRequest } from 'next/server';
import { POST as proxy } from '../company/[[...path]]/route';
import { verifyOperatorToken, unauthorizedResponse } from '@/app/lib/auth';
import { readBoundedBody } from '@/app/lib/integration-import';
import { handleOpenUI, OpenUIRequestError } from '@/app/lib/openui-server';

type ForwardedRequest = NonNullable<ConstructorParameters<typeof NextRequest>[1]>;
export const runtime = 'nodejs';
export const dynamic = 'force-dynamic';
export async function POST(request: NextRequest) {
  if (!verifyOperatorToken(request)) return unauthorizedResponse('json');
  const origin = request.headers.get('origin');
  if (origin && origin !== request.nextUrl.origin) return Response.json({ error: 'Cross-origin visual request refused' }, { status: 403 });
  const body = await readBoundedBody(request.body, 300 * 1024);
  if (!body.ok) return Response.json({ error: 'Visual request is too large' }, { status: 413 });
  try {
    const result = await handleOpenUI(JSON.parse(new TextDecoder().decode(body.bytes)), async (method, path, payload) => {
      const headers = new Headers(request.headers);
      headers.delete('content-length');
      headers.set('content-type', 'application/json');
      const url = new URL(`/api/company/${path.map(encodeURIComponent).join('/')}`, request.url);
      const init: ForwardedRequest = { method, headers };
      if (payload !== undefined) init.body = JSON.stringify(payload);
      const forwarded = new NextRequest(url, init);
      const response = await proxy(forwarded, { params: Promise.resolve({ path }) });
      const data: unknown = await response.json();
      if (!response.ok) {
        const error = isRecordValue(data) && 'error' in data ? String(data.error) : 'Company OS request failed';
        throw new OpenUIRequestError(error, response.status);
      }
      if (!isJsonValue(data)) throw new OpenUIRequestError('Invalid Company OS JSON response', 502);
      return data;
    });
    return Response.json(result, { headers: { 'Cache-Control': 'no-store' } });
  } catch (cause) {
    return Response.json({ error: cause instanceof Error ? cause.message : 'Visual request failed' }, { status: cause instanceof OpenUIRequestError ? cause.status : 400 });
  }
}
