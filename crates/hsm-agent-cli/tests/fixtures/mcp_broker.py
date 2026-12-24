#!/usr/bin/env python3
"""Fake MCP broker for src/mcp_bridge/desktop_tests.rs, started through a link in each test's own folder."""
import json, os, sys
surface = os.environ['COMPANY_OS_BROKER_MCP_SURFACE']
with open(os.path.join(os.path.dirname(__file__), 'started'), 'a') as file:
    file.write(surface + '\n')
for line in sys.stdin:
    request = json.loads(line)
    if 'id' not in request: continue
    method = request['method']
    if method == 'initialize':
        result = {'protocolVersion':'2025-06-18','capabilities':{'tools':{}},'serverInfo':{'name':'fixture','version':'1'}}
    elif method == 'tools/list':
        result = {'tools':[{'name':name,'description':name,'inputSchema':{'type':'object'}} for name in ['company_os_health','company_os_desktop_observe','company_os_desktop_computer']]}
    elif method == 'tools/call':
        if request['params'].get('arguments', {}).get('fail_transport'):
            sys.exit(0)
        result = {'content':[{'type':'text','text':surface + ':' + str(os.getpid()) + ':' + request['params']['name']}], 'isError':False}
        if request['params'].get('arguments', {}).get('fixture_large_output'):
            with open(os.path.join(os.path.dirname(__file__), 'large-output')) as file:
                result['content'] = [{'type':'text','text':file.read()}]
        if surface == 'desktop': result['content'].append({'type':'image','mimeType':'image/png','data':'aGVsbG8='})
    else: raise RuntimeError(method)
    print(json.dumps({'jsonrpc':'2.0','id':request['id'],'result':result}), flush=True)
