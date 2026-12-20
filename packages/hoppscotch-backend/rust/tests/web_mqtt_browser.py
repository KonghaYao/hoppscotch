"""MQTT 3.1.1 over a loopback WebSocket. Run as web_requests_browser.py."""

import threading
from concurrent.futures import Future

from playwright.sync_api import expect
from websockets.sync.server import serve

from web_browser import capture
from web_requests_browser import click, edit, navigate, ready, run_browser

TOPIC = "hop/probe"
MESSAGE = "MQTT-测试-894"
PUSH = "broker-ready-298"
CLIENT_ID = "test-mqtt"


def mqtt_string(value):
    data = value.encode("utf-8")
    return len(data).to_bytes(2, "big") + data


def exchange(connection):
    """Expect one short MQTT packet per frame from the Paho client."""
    topic = mqtt_string(TOPIC)

    def receive(header):
        packet = connection.recv(timeout=20)
        assert isinstance(packet, bytes) and packet[0] == header, packet
        # The packets in this fixture all use a single remaining-length byte.
        assert packet[1] == len(packet) - 2 < 128, packet
        return packet[2:]

    def publish(message):
        payload = topic + message.encode("utf-8")
        connection.send(bytes([0x30, len(payload)]) + payload)

    connect = receive(0x10)
    assert connect.startswith(mqtt_string("MQTT") + b"\x04")
    assert connect.endswith(mqtt_string(CLIENT_ID))
    connection.send(b"\x20\x02\x00\x00")  # CONNACK, clean session

    subscribe = receive(0x82)
    assert subscribe[2:-1] == topic and subscribe[-1] in (0, 1, 2)
    # Echo the packet identifier and grant QoS 0.
    connection.send(b"\x90\x03" + subscribe[:2] + b"\x00")
    publish(PUSH)

    payload = receive(0x30)
    assert payload == topic + MESSAGE.encode("utf-8"), payload
    publish("Observed:" + payload[len(topic):].decode("utf-8"))

    unsubscribe = receive(0xA2)
    assert unsubscribe[2:] == topic
    connection.send(b"\xb0\x02" + unsubscribe[:2])  # UNSUBACK
    assert receive(0xE0) == b""  # DISCONNECT


def mqtt(page, _fixture):
    finished = Future()

    def broker(connection):
        try:
            exchange(connection)
        except Exception as error:
            finished.set_exception(error)
        else:
            finished.set_result(None)

    navigate(page, "/realtime", "Realtime")
    ready(page, "realtime")
    page.locator('[aria-label="MQTT"]:visible').first.click()
    with serve(broker, "127.0.0.1", 0, subprotocols=["mqtt"]) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            endpoint = page.locator("#mqtt-url")
            endpoint.fill(f"ws://127.0.0.1:{server.socket.getsockname()[1]}")
            page.locator("#client-id").fill(CLIENT_ID)
            connect = page.locator("#connect")
            connect.click()
            expect(connect).to_contain_text("Disconnect")
            click(page, "New Subscription")
            topic = page.locator("#selectLabelAdd")
            topic.fill(TOPIC)
            topic.press("Enter")
            expect(page.locator("body")).to_contain_text(PUSH)

            page.locator("#event_name").fill(TOPIC)
            edit(page, 0, MESSAGE)
            click(page, "Send")
            expect(page.locator("body")).to_contain_text("Observed:" + MESSAGE)
            capture(page, "mqtt")

            unsubscribe = page.get_by_test_id("unsubscribe_mqtt_subscription")
            unsubscribe.locator("..").hover()
            unsubscribe.click()
            expect(unsubscribe).to_have_count(0)
            connect.click()
            expect(endpoint).to_be_enabled()
            # The UI may be enabled before the broker sees DISCONNECT.
            finished.result(timeout=5)
        finally:
            server.shutdown()
    print("PASS MQTT subscribe, server push, UTF-8 publish and reply, unsubscribe and disconnect")


if __name__ == "__main__":
    run_browser(mqtt)
