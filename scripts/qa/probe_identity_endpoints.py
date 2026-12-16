#!/usr/bin/env python3
"""GET-only, unauthenticated identity endpoint evidence; never submits an issue.

Run with --output <evidence.json>. A login redirect for issue drafts is recorded
as reachable, not proof of issue submission or ownership. No credentials are read.
"""
import argparse
import datetime
import json
import re
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
LIMIT = 4 * 1024 * 1024


class PublicRedirects(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        require_public(newurl)
        return super().redirect_request(req, fp, code, msg, headers, newurl)


def require_public(url):
    parsed = urllib.parse.urlsplit(url)
    if (parsed.scheme != 'https' or parsed.hostname not in {'github.com', 'api.github.com'}
            or parsed.username or parsed.password or parsed.port not in (None, 443)):
        raise ValueError(f'not an allowed public GitHub URL: {url}')


def probe(opener, name, url):
    require_public(url)
    result = dict(name=name, requested_url=url, method='GET', authenticated=False, passed=False)
    try:
        request = urllib.request.Request(url, headers={
            'User-Agent': 'RustPHP-public-identity-acceptance',
            'Accept': 'application/vnd.github+json' if name == 'UPDATE_FEED_URL' else 'text/html',
        })
        with opener.open(request, timeout=30) as response:
            body = response.read(LIMIT + 1)
            final = response.url
            require_public(final)
            result.update(status=response.status, final_url=final,
                          content_type=response.headers.get('Content-Type'), bytes_read=len(body))
            if len(body) > LIMIT:
                raise ValueError('response exceeds bounded evidence limit')
            if response.status != 200:
                raise ValueError(f'unexpected HTTP status {response.status}')
            if name == 'UPDATE_FEED_URL':
                releases = json.loads(body)
                if not isinstance(releases, list) or not all(
                        isinstance(item, dict) and isinstance(item.get('tag_name'), str)
                        and isinstance(item.get('assets'), list) for item in releases):
                    raise ValueError('response is not a GitHub Releases list')
                result.update(releases=len(releases), tags=[r['tag_name'] for r in releases],
                              published_release_available=any(not r.get('draft') for r in releases))
                # An empty valid feed is reachable but cannot verify update availability.
                result['passed'] = result['published_release_available']
            else:
                parsed = urllib.parse.urlsplit(final)
                login = parsed.path in {'/login', '/session'}
                expected = urllib.parse.urlsplit(url).path
                if parsed.hostname != 'github.com' or (parsed.path != expected and not login):
                    raise ValueError('issue draft redirected to an unexpected destination')
                if 'text/html' not in response.headers.get('Content-Type', ''):
                    raise ValueError('issue draft did not return HTML')
                result.update(passed=True, login_required=login, submission_verified=False)
    except (OSError, ValueError, urllib.error.URLError) as error:
        result['error'] = str(error)
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    source = (ROOT / 'crates/rustphp-core/src/identity.rs').read_text()
    # Disable cookies, ambient proxy credentials and netrc: public unauthenticated requests only.
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), PublicRedirects())
    results = []
    for name in ('UPDATE_FEED_URL', 'FEEDBACK_URL', 'CRASH_REPORT_URL'):
        match = re.search(r'pub const ' + name + r': &str\s*=\s*"([^"]+)";', source)
        if not match:
            raise ValueError(f'missing identity constant {name}')
        results.append(probe(opener, name, match[1]))
    evidence = dict(schema=1, timestamp_utc=datetime.datetime.now(datetime.timezone.utc).isoformat(),
                    checks=results, passed=all(row['passed'] for row in results),
                    boundaries=['No issue submitted; no crash data sent',
                                'Does not verify release signing, Store certification or endpoint ownership'])
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(evidence, indent=2) + '\n', encoding='utf-8')
    return 0 if evidence['passed'] else 1


if __name__ == '__main__':
    raise SystemExit(main())
