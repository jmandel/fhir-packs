import hashlib
import html
import unittest

from recover_publisher_metadata import verified_body


class MetadataRecoveryTest(unittest.TestCase):
    def test_verified_raw_body_and_call_identity(self):
        url = 'https://example.test/r4/metadata?x=a&y=b'
        raw = '{"resourceType":"CapabilityStatement"}\n'
        record = dict(method='GET', url=url, status=200, resp_len=len(raw.strip()),
                      resp_sha=hashlib.sha1(raw.encode()).hexdigest()[:16], bid='build', seq=1)
        chunk = f'<pre>GET {html.escape(url)} HTTP/1.1\n</pre><pre>200\n\n{raw}</pre>'
        self.assertEqual(verified_body(record, chunk), {"resourceType": "CapabilityStatement"})
        for change in ({"status": 502}, {"resp_sha": "other"}, {"url": url + '0'}):
            with self.assertRaises(ValueError):
                verified_body({**record, **change}, chunk)
        self.assertIsNone(verified_body(record, chunk.split('</pre>')[0]+'</pre>'))
