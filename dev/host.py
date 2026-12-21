"""Exercise the actual LNbits extension manager in a disposable FakeWallet server."""

import asyncio
import hashlib
import json
import os
from pathlib import Path
import secrets
import socket
import sys
import tempfile
from zipfile import ZipFile
from unittest.mock import patch
import httpx
import uvicorn

ROOT = Path(__file__).resolve().parents[1]
CORE = Path(os.environ["LNBITS_CORE_PATH"]).resolve()
CONFIG = json.loads((ROOT / "config.json").read_text())
EXT, VERSION = (CONFIG["id"], CONFIG["version"])
ZIP = ROOT / "dist" / f"{EXT}-{VERSION}.zip"
REGISTRY = "https://raw.githubusercontent.com/lnbits/lnbits-extensions-wasm/main/extensions-dev.json"
PUBLISHED = False
SOURCE = REGISTRY if PUBLISHED else "https://fixtures.invalid/extensions-dev.json"
ORIGINAL = None
ORIGINAL_MANIFEST = "https://fixtures.invalid/python.json"


def local_artifacts():
    """Only substitute external fixture bytes. The installer checks the digest."""
    from lnbits.core.models import extensions
    from wasmtime import Engine
    from wasmtime.component import Component

    with ZipFile(ZIP) as archive:
        engine = Engine()
        module = Component(engine, archive.read(f"{EXT}/" + CONFIG["wasm"]["module"]))
        exports = module.type.exports(engine)
        for export in CONFIG["wasm"]["exports"]:
            assert export["name"] in exports, export
    archive_url = f"https://fixtures.invalid/{ZIP.name}"
    details_url = "https://fixtures.invalid/config.json"
    release = dict(
        CONFIG,
        archive=archive_url,
        details_link=details_url,
        hash=hashlib.sha256(ZIP.read_bytes()).hexdigest(),
        repo=f"https://github.com/lnbits/{EXT}",
    )
    metadata = {SOURCE: {"extensions": [release]}, details_url: CONFIG}
    archives = {archive_url: ZIP}

    async def fetch(url, error_msg):
        return metadata[url]

    async def download(url, save_path):
        save_path.write_bytes(archives[url].read_bytes())

    extensions.extension_metadata_get = fetch
    extensions.download_url_async = download


async def run_tests(base):
    manager = "/api/v1/extension"
    endpoint = f"{manager}/{EXT}"
    async with httpx.AsyncClient(base_url=base, timeout=90, trust_env=False) as api:
        password = secrets.token_hex(18)
        login = await api.put(
            "/api/v1/auth/first_install",
            json={
                "username": "extension_admin",
                "password": password,
                "password_repeat": password,
                "first_install_token": "",
            },
        )
        token = login.raise_for_status().json()["access_token"]
        api.headers["Authorization"] = f"Bearer {token}"
        releases = (await api.get(endpoint + "/releases")).raise_for_status().json()
        matches = [
            r
            for r in releases
            if r["version"] == VERSION and r["source_repo"] == SOURCE
        ]
        assert len(matches) == 1, releases
        release = matches[0]
        assert release["hash"] == hashlib.sha256(ZIP.read_bytes()).hexdigest()
        assert {p["id"] for p in release["permissions"]} == {
            p["id"] for p in CONFIG["permissions"]
        }
        response = await api.post(
            manager,
            json={
                "ext_id": EXT,
                "archive": release["archive"],
                "source_repo": SOURCE,
                "version": VERSION,
                "permissions": release["permissions"],
            },
        )
        if response.is_error:
            raise RuntimeError(
                f"Install failed ({response.status_code}) {response.text[:400]}"
            )
        for action in ("deactivate", "activate", "enable"):
            result = await api.put(f"{endpoint}/{action}")
            assert result.raise_for_status().json()["success"], action
        print("Verified installation, permissions and reactivation", EXT, flush=True)
        url = "/api/v1/ext/" + EXT
        wallet = (
            (await api.post("/api/v1/wallet", json={"name": "Test"}))
            .raise_for_status()
            .json()
        )

        async def call(method, route, payload=None):
            result = await api.request(method, url + route, json=payload)
            if result.is_error:
                raise RuntimeError(
                    f"{EXT} {route}: {result.status_code} {result.text[:300]}"
                )
            return result.json()

        board = await call("GET", "/dashboard")
        assert "entries" in board, board
        data = dict(
            action="create",
            title="Fixture",
            wallet=wallet["id"],
            origin=base,
            description="Test",
        )
        entry = await call("POST", "/manage", data)
        assert entry["active"], entry
        path = "/view/" + entry["id"]
        shown = await call("GET", path)
        assert (
            "wallet" not in shown and "secret" not in shown and ("k1" not in shown)
        ), shown
        task = await call(
            "POST", "/manage", dict(action="add", id=entry["id"], task="Write tests")
        )
        assert task["stage"] == "todo", task
        assert (await call("GET", path))["tasks"][0]["id"] == task["id"]
        assert (
            await api.post(
                url + "/submit/" + entry["id"],
                json={"action": "pay", "taskId": task["id"]},
            )
        ).status_code == 400
        from types import SimpleNamespace
        from lnbits.core.services.payments import create_invoice, pay_invoice
        from lnbits.exceptions import PaymentError

        async def rejected(path, payload):
            result = await api.post(url + path, json=payload)
            assert result.status_code == 400, result.text[:300]

        board_id = entry["id"]
        guest = "/submit/" + board_id
        await rejected(guest, dict(action="add", task="Forbidden"))
        entry = await call(
            "POST",
            "/manage",
            dict(data, action="edit", id=board_id, publicEdit=True, publicTasks=True),
        )
        manifest = await api.get("/ext-manifest/taskboard/p/" + board_id)
        assert manifest.raise_for_status().json()["name"] == "Fixture"
        await rejected(guest, dict(action="add", task="Forbidden", assignee="bad"))
        added = await call(
            "POST", guest, dict(action="add", task="Guest", reward=9, status="paid")
        )
        assert added["reward"] == 0 and added["status"] == "open"
        edit = dict(taskId=added["id"], version=1, action="move", stage="doing")
        await rejected(guest, dict(edit, assignee="Mallory"))
        edited = await call("POST", guest, dict(edit, notes="progress"))
        assert edited["version"] == 2 and edited["notes"] == "progress"
        await rejected(guest, edit)
        await rejected(guest, dict(edit, version=2, action="delete"))
        completed = await call(
            "POST",
            "/manage",
            dict(edit, id=board_id, version=2, stage="done", task="Guest"),
        )
        await call(
            "POST",
            "/manage",
            dict(edit, id=board_id, version=completed["version"], action="complete"),
        )
        other = await call(
            "POST", "/manage", dict(data, title="Another", publicDelete=True)
        )
        await rejected(
            "/submit/" + other["id"],
            dict(action="delete", taskId=task["id"], version=1),
        )
        await call("POST", "/manage", dict(action="remove", id=other["id"]))
        await call(
            "POST",
            "/manage",
            dict(
                data,
                action="edit",
                id=board_id,
                publicTasks=True,
                publicEdit=True,
                publicAssign=True,
                publicDelete=True,
            ),
        )
        listing = await call(
            "GET", "/dashboard?list=tasks&search=progress&sort=stage&desc=true"
        )
        assert (
            listing["tasksTotal"] == 1 and listing["orders"][0]["status"] == "complete"
        )
        print(
            "Verified collaboration, stale edits, board isolation and web manifest",
            EXT,
            flush=True,
        )

        recipient = (
            (await api.post("/api/v1/wallet", json={"name": "Recipient"}))
            .raise_for_status()
            .json()
        )
        (
            await api.put(
                "/users/api/v1/balance", json={"id": wallet["id"], "amount": 5000}
            )
        ).raise_for_status()
        destination = "tester@example.org"
        invoice = await create_invoice(
            wallet_id=recipient["id"], amount=21, memo="Test reward"
        )
        reward = await call(
            "POST",
            "/manage",
            dict(
                action="add",
                id=board_id,
                task="Payment",
                stage="done",
                assignee=destination,
                reward=21,
            ),
        )
        pay = dict(
            action="pay",
            id=board_id,
            taskId=reward["id"],
            wallet=wallet["id"],
            destination=destination,
            version=1,
            reward=21,
        )
        await rejected("/manage", dict(pay, destination="mallory@example.org"))
        await rejected(guest, {k: v for k, v in pay.items() if k != "id"})

        async def resolve(data, wallet):
            assert data.amount == 21000 and str(data.lnurl) == destination
            return None, SimpleNamespace(pr=invoice.bolt11, successAction=None)

        async def lost_response(**kwargs):
            result = await pay_invoice(**kwargs)
            assert result.success
            raise PaymentError("Simulated lost reply")

        lookup = "lnbits.core.services.lnurl.fetch_lnurl_pay_request"
        with patch(lookup, side_effect=ValueError("test rejection")):
            await rejected("/manage", pay)
        with patch(lookup, resolve), patch(
            "lnbits.core.services.payments.pay_invoice", lost_response
        ):
            await rejected("/manage", pay)
        locked = next(
            t for t in (await call("GET", path))["tasks"] if t["id"] == reward["id"]
        )
        assert locked["status"] == "uncertain" and "hash" not in locked
        await rejected("/manage", dict(action="remove", id=board_id))
        await rejected("/manage", dict(pay, version=locked["version"]))
        await rejected(
            guest, dict(action="delete", taskId=locked["id"], version=locked["version"])
        )
        recovered = await call(
            "POST", "/manage", dict(pay, action="reconcile", version=locked["version"])
        )
        assert recovered["status"] == "paid"
        await rejected("/manage", dict(pay, version=recovered["version"]))
        second = await call(
            "POST",
            "/manage",
            dict(
                action="add",
                id=board_id,
                task="Replay",
                stage="done",
                assignee=destination,
                reward=21,
            ),
        )
        with patch(lookup, resolve):
            await rejected("/manage", dict(pay, taskId=second["id"]))
        invoice = await create_invoice(
            wallet_id=recipient["id"], amount=21, memo="Second reward"
        )
        with patch(lookup, resolve):
            paid = await call("POST", "/manage", dict(pay, taskId=second["id"]))
        assert paid["status"] == "paid"
        third = await call(
            "POST",
            "/manage",
            dict(
                action="add",
                id=board_id,
                task="Declined",
                stage="done",
                assignee=destination,
                reward=21,
            ),
        )
        invoice = await create_invoice(
            wallet_id=recipient["id"], amount=21, memo="Simulated failure"
        )
        failure = SimpleNamespace(
            status="failed",
            checking_id=invoice.checking_id,
            payment_hash=invoice.payment_hash,
            amount=-21000,
            fee=0,
            pending=False,
            success=False,
        )
        third_pay = dict(pay, taskId=third["id"])
        with patch(lookup, resolve), patch(
            "lnbits.core.services.payments.pay_invoice", return_value=failure
        ) as attempted:
            failed = await call("POST", "/manage", third_pay)
            assert failed["status"] == "failed"
            await rejected("/manage", third_pay)
            await rejected("/manage", dict(third_pay, version=failed["version"]))
            assert attempted.await_count == 1
        invoice = await create_invoice(
            wallet_id=recipient["id"], amount=21, memo="Approved retry"
        )
        with patch(lookup, resolve):
            retried = await call(
                "POST", "/manage", dict(third_pay, version=failed["version"])
            )
        assert retried["status"] == "paid"
        print(
            "Verified LNURL lookup failure, payout, lost reply, reconciliation and replay protection",
            EXT,
            flush=True,
        )
        print("Verified owner and public routes", EXT, flush=True)
        browser = await asyncio.create_subprocess_exec(
            "node",
            "dev/browser.mjs",
            cwd=ROOT,
            env=dict(
                os.environ, BASE_URL=base, ADMIN_TOKEN=token, ENTRY_ID=entry["id"]
            ),
        )
        if await browser.wait():
            raise RuntimeError("Browser verification failed")


async def test_server(data):
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
        base = f"http://127.0.0.1:{port}"
        os.environ.update(
            HOST="127.0.0.1",
            PORT=str(port),
            LNBITS_BASEURL=base,
            LNBITS_BACKEND_WALLET_CLASS="FakeWallet",
            LNBITS_ADMIN_UI="true",
            LNBITS_ALLOW_NEW_ACCOUNTS="true",
            LNBITS_DATA_FOLDER=data,
            LNBITS_DATABASE_URL="",
            LNBITS_EXTENSIONS_PATH=data,
            LNBITS_WASM_EXTENSIONS_PATH=f"{data}/wasm_extensions",
            LNBITS_EXTENSIONS_MANIFESTS=json.dumps(
                [ORIGINAL_MANIFEST] if ORIGINAL else []
            ),
            LNBITS_EXTENSIONS_DEFAULT_INSTALL="[]",
            LNBITS_WASM_EXTENSIONS_MANIFESTS=json.dumps([SOURCE]),
            AUTH_HTTPS_ONLY="false",
            DEBUG="false",
            LNBITS_ENABLE_LOG_TO_FILE="false",
        )
        os.chdir(CORE)
        sys.path.insert(0, str(CORE))
        from lnbits.app import create_app
        from lnbits.settings import settings

        assert Path(settings.lnbits_path).resolve() == CORE / "lnbits"
        assert settings.lnbits_backend_wallet_class == "FakeWallet"
        if not PUBLISHED:
            local_artifacts()
        from lnbits.core import tasks
        from lnbits.utils import exchange_rates

        async def test_price(currency):
            return 100000.0

        async def test_rates(currency):
            return [("fixture", 100000.0)]

        tasks.btc_price_from_aggregator = exchange_rates.btc_price_from_aggregator = (
            test_price
        )
        tasks.btc_rates = exchange_rates.btc_rates = test_rates
        server = uvicorn.Server(uvicorn.Config(create_app(), log_level="warning"))
        serving = asyncio.create_task(server.serve(sockets=[sock]))
        try:
            async with asyncio.timeout(90):
                while not server.started:
                    if serving.done():
                        raise RuntimeError("Core failed to start")
                    await asyncio.sleep(0.05)
            await run_tests(base)
        finally:
            server.should_exit = True
            await asyncio.wait_for(serving, 15)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as data:
        asyncio.run(test_server(data))
