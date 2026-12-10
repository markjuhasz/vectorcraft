import asyncio
import json

import pytest

from vc_client import Endpoint, VectorCraftClient, VectorCraftError, resolve_endpoint


def test_explicit_token_file_wins(tmp_path):
    f = tmp_path / "t"
    f.write_text("abc\n")
    ep = resolve_endpoint(token_file=str(f), env={"VECTORCRAFT_CONTROL_TOKEN": "env"})
    assert ep.token == "abc" and ep.port == 7979


def test_agent_files_in_config_dir(tmp_path):
    tok = tmp_path / "agent-control.token"
    tok.write_text("from-window")
    (tmp_path / "agent-connection.json").write_text(json.dumps({"port": 51234, "tokenFile": str(tok)}))
    ep = resolve_endpoint(env={"VECTORCRAFT_CONFIG_DIR": str(tmp_path)})
    assert (ep.port, ep.token) == (51234, "from-window")


def test_portable_data_dir(tmp_path):
    data = tmp_path / "VectorCraftData"
    data.mkdir()
    (data / "agent-control.token").write_text("portable")
    assert resolve_endpoint(data_dir=str(tmp_path), env={}).token == "portable"


def test_no_prefs_skips_settings_folder(tmp_path):
    (tmp_path / "agent-control.token").write_text("x")
    with pytest.raises(VectorCraftError, match="VECTORCRAFT_NO_PREFS"):
        resolve_endpoint(env={"VECTORCRAFT_CONFIG_DIR": str(tmp_path), "VECTORCRAFT_NO_PREFS": "1"})


def test_wrong_token_is_refused():
    async def go():
        async def handle(r, w):
            await r.readline()
            w.write(b'{"id":"auth","ok":false,"error":"authentication required"}\n')
            await w.drain()
            w.close()

        server = await asyncio.start_server(handle, "127.0.0.1", 0)
        port = server.sockets[0].getsockname()[1]
        async with server:
            with pytest.raises(VectorCraftError, match="refused"):
                await VectorCraftClient(Endpoint("127.0.0.1", port, "bad")).connect()

    asyncio.run(go())
