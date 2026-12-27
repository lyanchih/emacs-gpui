"""One connection per GPUI request. Credentials arrive on stdin."""
import base64
import datetime
import json
import re
import ssl
import sys

LIMIT = 100_000


def statement(kind, request):
    action = request["action"]
    pg = kind == "postgres"
    scope = ("table_schema NOT IN ('pg_catalog','information_schema') "
             "AND table_schema NOT LIKE 'pg_toast%'" if pg else "((DATABASE() IS NULL AND table_schema NOT IN "
             "('information_schema','mysql','performance_schema','sys')) "
             "OR table_schema = DATABASE())")
    if action == "tables":
        return ("SELECT table_schema, table_name, table_type FROM information_schema.tables "
                f"WHERE {scope} ORDER BY 1, 2"), None
    if action == "query":
        query = request["value"].strip().removesuffix(";").strip()
        if not re.match(r"(?i)select\s", query) or ";" in query or "\0" in query:
            raise ValueError("Enter one SELECT statement")
        return query, None
    schema, table = request["schema"], request["value"]
    if action == "columns":
        return ("SELECT column_name, data_type, is_nullable, column_default "
                "FROM information_schema.columns WHERE table_schema = %s "
                "AND table_name = %s ORDER BY ordinal_position"), (schema, table)
    if action != "preview":
        raise ValueError("Unknown action")
    quote = '"' if pg else chr(96)
    name = ".".join(quote + s.replace(quote, quote * 2) + quote for s in (schema, table))
    return f"SELECT * FROM {name} LIMIT 1000", None


def cell(value):
    if value is None:
        return "NULL"
    if isinstance(value, bytes):
        return f"[{len(value)} bytes]"
    return str(value)


def database(kind, request):
    query, params = statement(kind, request)
    options = dict(host=request["host"], port=request["port"], user=request["user"],
                   password=request["password"], connect_timeout=10)
    if kind == "postgres":
        import psycopg
        db = psycopg.connect(**options, dbname=request["database"],
                             sslmode="verify-full" if request["tls"] else "disable")
        db.read_only = True
        db.execute("SET LOCAL statement_timeout = '30s'")
        cursor = db.cursor(name="gpui_rows")
    else:
        import pymysql
        db = pymysql.connect(**options, database=request["database"], read_timeout=30,
                             ssl=ssl.create_default_context() if request["tls"] else None,
                             ssl_disabled=not request["tls"])
        db.cursor().execute("START TRANSACTION READ ONLY")
        cursor = db.cursor(pymysql.cursors.SSCursor)
    try:
        with db.cursor() as meta:
            meta.execute(*statement(kind, dict(action="tables")))
            catalog = [[row[0], row[1]] for row in meta]
            print(json.dumps(dict(catalog=catalog)), flush=True)
            if request["action"] == "tables":
                if not catalog:
                    print(json.dumps(dict(status="No visible tables")))
                    return
                schema, table = catalog[0]
                request = dict(request, action="preview", schema=schema, value=table)
                query, params = statement(kind, request)
            fields = {}
            note = request["action"]
            if request["action"] == "preview":
                meta.execute(*statement(kind, dict(request, action="columns")))
                fields = {row[0]: [cell(v) for v in row] for row in meta}
                note = f'{request["schema"]}.{request["value"]}'
        cursor.execute(query, params)
        header = [col[0] for col in cursor.description]
        if kind == "postgres":
            def type_name(code):
                info = db.adapters.types.get(code)
                return info.name if info else f"oid {code}"
        else:
            from pymysql.constants import FIELD_TYPE
            names = {v: k for k, v in vars(FIELD_TYPE).items() if isinstance(v, int)}

            def type_name(code):
                return names.get(code, f"type {code}")
        types = [fields[col[0]][1] if col[0] in fields else type_name(col[1])
                 for col in cursor.description]
        rows = []
        for row in cursor:
            if len(rows) == LIMIT:
                note += f" · First {LIMIT} rows only"
                break
            rows.append([cell(v) for v in row])
        print(json.dumps(dict(header=header, rows=rows, types=types, note=note,
                              fields=list(fields.values())), ensure_ascii=False))
    finally:
        db.close()


def mqtt(request):
    import paho.mqtt.client as paho

    def connected(client, userdata, flags, reason, properties):
        if reason.is_failure:
            raise ValueError(str(reason))
        result, _ = client.subscribe(request["value"])
        if result != paho.MQTT_ERR_SUCCESS:
            raise ValueError(paho.error_string(result))

    def subscribed(client, userdata, mid, reasons, properties):
        if any(code.is_failure for code in reasons):
            raise ValueError("Subscription rejected")
        print(json.dumps({"status": "Subscribed · " + request["value"]}))

    def message(client, userdata, msg):
        stamp = datetime.datetime.now().isoformat(timespec="seconds")
        print(json.dumps(dict(stamp=stamp, topic=msg.topic,
                              payload=base64.b64encode(msg.payload).decode())))

    client = paho.Client(paho.CallbackAPIVersion.VERSION2, reconnect_on_failure=False)
    if request["user"]:
        client.username_pw_set(request["user"], request["password"])
    if request["tls"]:
        client.tls_set()
    client.on_connect = connected
    client.on_subscribe = subscribed
    client.on_message = message
    client.connect(request["host"], request["port"])
    client.loop_forever()
    raise ConnectionError("Disconnected · g to reconnect")


if __name__ == "__main__":
    try:
        request = json.loads(sys.stdin.readline())
        if sys.argv[1] == "mqtt":
            mqtt(request)
        else:
            database(sys.argv[1], request)
    except Exception as error:
        print(json.dumps({"status": str(error)}))
