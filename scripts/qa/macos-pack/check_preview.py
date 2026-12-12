#!/usr/bin/env python3
"""Evaluates the reports of macos_browser_acceptance. Prints STATUS<TAB>name<TAB>detail lines."""
import json
import sys


def load(path):
    try:
        return json.load(open(path, encoding='utf-8'))
    except Exception as error:  # an empty or truncated report is a failure of that step
        return {'_error': f'{path}: {error}'}


def report(name, ok, detail='', required=True):
    status = 'PASS' if ok else ('FAIL' if required else 'INFO')
    print(f'{status}\t{name}\t{detail}')


host = load(sys.argv[1])
if '_error' in host:
    report('WKWebView child view: report', False, host['_error'])
else:
    for name, value in host.get('checks', {}).items():
        report(f'WKWebView child view: {name}', value is True, '', required=name != 'screen_capture')
    report('WKWebView child view: all steps', host.get('ok') is True,
           ' '.join(host.get('events', [])) + ' | requests ' + ' '.join(host.get('requests', []))
           + (' | ' + str(host.get('host_error') or host.get('window_error') or '')))

browsers = load(sys.argv[2])
if '_error' in browsers:
    report('browsers: report', False, browsers['_error'])
    sys.exit(0)
report('browsers: unsafe URLs are rejected', browsers.get('rejected_urls') == [True, True, True],
       str(browsers.get('rejected_urls')))
for name, entry in browsers.get('detection', {}).items():
    report(f'browsers: stock entry {name}', True,
           f"{entry.get('configured')} installed={entry.get('installed')} enabled={entry.get('enabled')}", required=False)
safari = browsers.get('detection', {}).get('Safari', {})
report('Safari: stock entry is enabled and installed', safari.get('enabled') is True and safari.get('installed') is True)
for run in browsers.get('open_in_browser', []):
    name = run.get('browser')
    required = name == 'Safari'
    if 'skipped' in run:
        report(f'{name}: open in browser', False, 'skipped: ' + run['skipped'], required)
        continue
    agent = run.get('user_agent', '')
    detail = (f"loaded={run.get('loaded')} js={run.get('javascript')} css={run.get('stylesheet')} "
              f"navigation={run.get('navigation')} one_arg={run.get('url_is_one_argument')} "
              f"launcher_exited={run.get('launcher_exited')} {run.get('load_ms')} ms UA: {agent}"
              + ('' if run.get('ok') else f" | {run.get('error', '')} {run.get('output_tail', '')}"))
    report(f'{name}: open in browser through the preview host (render, JS, CSS, link)',
           run.get('ok') is True and run.get('url_is_one_argument') is True, detail, required)
    marker = {'Safari': 'Safari/', 'Chrome': 'Chrome/', 'Firefox': 'Firefox/', 'Edge': 'Edg/'}.get(name, '')
    wrong = name == 'Safari' and ('Chrome/' in agent or 'Firefox/' in agent)
    report(f'{name}: the page was loaded by {name}', marker in agent and not wrong, agent, required)
    report(f'{name}: quit afterwards', run.get('quit', {}).get('gone') is True, str(run.get('quit')), required)
url = browsers.get('open_url', {})
report('Safari: Open URL passes the address unchanged as one argument',
       url.get('ok') is True and url.get('request') == url.get('expected_target')
       and url.get('url_is_one_argument') is True,
       f"request={url.get('request')} UA: {url.get('user_agent')}")
embedded = browsers.get('embedded')
if embedded is None:
    report('built-in preview: report', False, 'missing')
else:
    agent = embedded.get('user_agent', '')
    report('built-in preview (WKWebView in the installed IDE): render, JS, CSS, link',
           embedded.get('ok') is True,
           f"loaded={embedded.get('loaded')} js={embedded.get('javascript')} css={embedded.get('stylesheet')} "
           f"navigation={embedded.get('navigation')} exit={embedded.get('exit')} killed={embedded.get('killed_after_timeout')} "
           f"{embedded.get('load_ms')} ms UA: {agent}"
           + ('' if embedded.get('ok') else ' | log: ' + ' / '.join(embedded.get('log', [])[:6])))
    report('built-in preview: loaded by WebKit, not a browser application',
           'AppleWebKit/' in agent and 'Chrome/' not in agent and 'Version/' not in agent, agent, required=False)
    report('built-in preview: screen capture', embedded.get('screen_capture') is True, '', required=False)
