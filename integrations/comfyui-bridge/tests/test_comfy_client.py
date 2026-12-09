import asyncio

import httpx

import comfy_client as cc


def test_outputs_waits_for_the_history_entry():
    """ComfyUI reports success on the websocket a moment before /history has the run."""
    calls = {"history": 0}

    def http(request: httpx.Request) -> httpx.Response:
        if request.url.path == "/history/p1":
            calls["history"] += 1
            if calls["history"] < 3:
                return httpx.Response(200, json={})
            return httpx.Response(200, json={"p1": {"status": {"completed": True}, "outputs": {"16": {"images": [{"filename": "o.png", "subfolder": "", "type": "output"}]}}}})
        if request.url.path == "/view":
            return httpx.Response(200, content=b"png")
        return httpx.Response(404)

    async def go():
        async with cc.ComfyClient("http://comfy", transport=httpx.MockTransport(http)) as c:
            return await c._outputs("p1", "16", delay=0)

    assert asyncio.run(go()) == [b"png"]
    assert calls["history"] == 3
