"""Authenticated Aqara Streamable HTTP MCP client; credentials stay in Keychain."""
import json
import subprocess
import urllib.error
import urllib.request
from urllib.parse import urlparse


class AqaraRemote:
    def __init__(self):
        def credential(account):
            result = subprocess.run(
                ["security", "find-generic-password", "-s", "aqara-mcp", "-a", account, "-w"],
                capture_output=True, text=True, check=True,
            )
            return result.stdout.strip()
        self.url = credential("mcp_url")
        parsed = urlparse(self.url)
        if parsed.scheme != "https" or parsed.hostname != "agent.aqara.com" or parsed.path != "/open/mcp":
            raise ValueError("Expected official Aqara MCP URL https://agent.aqara.com/open/mcp")
        self.headers = {"Authorization": "Bearer " + credential("api_key"),
                        "Accept": "application/json, text/event-stream", "Content-Type": "application/json"}
        self.counter = 0
        self.rpc("initialize", {"protocolVersion": "2025-06-18", "capabilities": {},
                                "clientInfo": {"name": "home-agent", "version": "0.1"}})
        self.rpc("notifications/initialized", {}, notification=True)

    def rpc(self, method, params, notification=False):
        self.counter += 1
        payload = {"jsonrpc": "2.0", "method": method, "params": params}
        if not notification:
            payload["id"] = self.counter
        request = urllib.request.Request(self.url, data=json.dumps(payload).encode(), headers=self.headers)
        try:
            with urllib.request.urlopen(request, timeout=25) as response:
                session = response.headers.get("Mcp-Session-Id")
                if session:
                    self.headers["Mcp-Session-Id"] = session
                raw = response.read().decode()
        except urllib.error.HTTPError as error:
            # Never echo request headers or credentials in errors.
            raise RuntimeError(f"Aqara remote MCP HTTP {error.code}") from None
        except urllib.error.URLError:
            raise RuntimeError("Aqara remote MCP network request failed") from None
        if not raw.strip():
            if notification:
                return {}
            raise RuntimeError("Aqara remote MCP returned an empty response")
        if raw.lstrip().startswith("{"):
            result = json.loads(raw)
        else:
            result = None
            for event in raw.split("\n\n"):
                data = "\n".join(line[5:].strip() for line in event.splitlines() if line.startswith("data:"))
                if data:
                    message = json.loads(data)
                    if message.get("id") == payload.get("id"):
                        result = message
                        break
            if result is None:
                raise RuntimeError("Aqara remote MCP response lacked the requested message")
        if result.get("error") or result.get("result", {}).get("isError"):
            raise RuntimeError("Aqara remote MCP tool failed: " + json.dumps(result, ensure_ascii=False))
        return result

    def call(self, name, arguments):
        return self.rpc("tools/call", {"name": name, "arguments": arguments})
