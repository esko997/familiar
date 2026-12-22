"""Shared guardrails for opt-in inference tests on fictional examples."""

import ipaddress
import json
import urllib.parse
import urllib.request


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args, **kwargs):
        return None


def private_url(raw):
    endpoint = urllib.parse.urlsplit(raw)
    address = ipaddress.ip_address(endpoint.hostname)
    if (
        endpoint.scheme not in {"http", "https"}
        or endpoint.username is not None
        or endpoint.password is not None
        or endpoint.query
        or endpoint.fragment
        or endpoint.path.rstrip("/") != "/v1"
        or not address.is_private
        or address.is_unspecified
        or address.is_link_local
        or address.is_multicast
    ):
        raise ValueError(
            "Use a trusted private IP address ending in /v1 with no credentials"
        )
    return raw.rstrip("/")


def transport():
    return urllib.request.build_opener(urllib.request.ProxyHandler({}), NoRedirect())


def inventory(opener, url, model):
    with opener.open(url + "/models", timeout=4) as response:
        data = response.read(65536)
    if model not in [item["id"] for item in json.loads(data)["data"]]:
        raise RuntimeError("The requested model is not advertised by this server")
    return data
