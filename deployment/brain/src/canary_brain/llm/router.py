"""Build clients once per worker and share the same spending ledger."""

from __future__ import annotations

from collections.abc import Callable
from contextlib import AsyncExitStack
from typing import TYPE_CHECKING

from openai import AsyncOpenAI

from ..decision2 import Decision2, OrderRouter
from ..gateway import GatewayProvider
from ..provider import Provider
from ..recording import Recorder
from ..store import Store
from ..testing import FakeProvider

if TYPE_CHECKING:
    from ..runtime import Configuration


def build_routes(
    configuration: Configuration,
    ledger: Store,
    recorder: Recorder | None,
    clients: AsyncExitStack,
    read_credential: Callable[..., str],
    *,
    fast_slots: int,
    planning_slots: int,
    openai_client: type[AsyncOpenAI] = AsyncOpenAI,
    direct_provider: type[Provider] = Provider,
    gateway_provider: type[GatewayProvider] = GatewayProvider,
    offline_provider: type[FakeProvider] = FakeProvider,
) -> tuple[Provider | FakeProvider, OrderRouter | None]:
    orders = None
    if configuration.provider == "openai":
        if configuration.credential_file is None:
            raise ValueError("OpenAI provider requires a private credential file")
        client = openai_client(
            api_key=read_credential(configuration.credential_file),
            max_retries=0,
            base_url="https://api.openai.com/v1",
            timeout=45,
        )
        clients.push_async_callback(client.close)
        if configuration.decision2:
            from .google import GoogleOrders

            key = read_credential(configuration.credential_file, "GEMINI_API_KEY")
            orders = OrderRouter(
                configuration.decision2, GoogleOrders.connect(ledger, key, clients)
            )
        provider: Provider | FakeProvider = direct_provider(
            ledger,
            client,
            configuration.decision_timeout,
            recorder=recorder,
            run_cap=configuration.run_cap_nanousd,
            fast_slots=fast_slots,
            planning_slots=planning_slots,
        )
    elif configuration.provider == "litellm":
        if configuration.credential_file is None or configuration.gateway is None:
            raise ValueError(
                "LiteLLM requires a private gateway credential and model mapping"
            )
        key = read_credential(configuration.credential_file, "LITELLM_API_KEY")
        client = openai_client(
            api_key=key,
            base_url=configuration.gateway.base_url,
            max_retries=0,
            timeout=45,
        )
        clients.push_async_callback(client.close)
        if configuration.decision2:
            mapping = configuration.decision2.gateway()
            order_client = openai_client(
                api_key=key, base_url=mapping.base_url, max_retries=0, timeout=2
            )
            clients.push_async_callback(order_client.close)
            orders = OrderRouter(
                configuration.decision2,
                Decision2(
                    ledger,
                    order_client,
                    gateway=mapping,
                    fast_slots=1,
                ),
            )
        responses = None
        if configuration.responses_gateway is not None:
            responses_client = openai_client(
                api_key=key,
                base_url=configuration.responses_gateway.base_url,
                max_retries=0,
                timeout=45,
            )
            clients.push_async_callback(responses_client.close)
            responses = gateway_provider(
                ledger,
                responses_client,
                configuration.decision_timeout,
                gateway=configuration.responses_gateway,
                recorder=recorder,
                run_cap=configuration.run_cap_nanousd,
                fast_slots=fast_slots,
                planning_slots=planning_slots,
            )
        provider = gateway_provider(
            ledger,
            client,
            configuration.decision_timeout,
            gateway=configuration.gateway,
            responses=responses,
            recorder=recorder,
            run_cap=configuration.run_cap_nanousd,
            fast_slots=fast_slots,
            planning_slots=planning_slots,
        )
    else:
        provider = offline_provider()

    return provider, orders
