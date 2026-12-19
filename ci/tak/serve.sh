#!/usr/bin/env bash
# Start the official TAK Server (built from TAK-Product-Center/Server, GPL-3.0, never committed
# here) with its own certificate scripts and a PostGIS database, listening for CoT over TLS with
# client certificates on 8089, as real TAK setups do. CI only.
#
#   ci/tak/serve.sh <TAK source dir> <run dir>
#
# Leaves in <run dir>/certs/files: ca.pem, sender.pem/.key and listener.pem/.key (keys without a
# passphrase, for the clients), and the server's keystores.
set -euo pipefail
src=$(realpath "$1")
mkdir -p "$2"
run=$(realpath "$2")

cp "$src"/src/takserver-core/build/libs/takserver-core-*.war "$run/takserver.war"
cp "$src"/src/takserver-schemamanager/build/libs/schemamanager-*-uber.jar "$run/schemamanager.jar"
cp -r "$src/src/takserver-core/scripts/certs" "$run/certs"
cp "$src/src/takserver-core/example/TAKIgniteConfig.example.xml" "$run/TAKIgniteConfig.xml"
# TAK's own example config (GPL, so edited here at run time, never committed): the TLS input
# on 8089 only, and the database password this script sets.
sed -e '/<input _name="quic"/d' -e 's|username="martiuser" password=""|username="martiuser" password="pidgin-ci"|' \
  "$src/src/takserver-core/example/CoreConfig.example.xml" > "$run/CoreConfig.xml"
grep -q 'password="pidgin-ci"' "$run/CoreConfig.xml"

cd "$run/certs"
export STATE=CI CITY=CI ORGANIZATIONAL_UNIT=pidgin-ci
./makeRootCa.sh --ca-name pidgin-ci-root > /dev/null
./makeCert.sh server takserver > /dev/null
for client in sender listener; do
  ./makeCert.sh client "$client" > /dev/null
  openssl pkey -in "files/$client.key" -passin pass:atakatak -out "files/$client.nopass.key"
done

docker run -d --rm --name pidgin-takdb -p 5432:5432 \
  -e POSTGRES_USER=martiuser -e POSTGRES_PASSWORD=pidgin-ci -e POSTGRES_DB=cot \
  postgis/postgis:15-3.3 > /dev/null
for _ in $(seq 60); do
  docker exec pidgin-takdb pg_isready -U martiuser -d cot -h 127.0.0.1 > /dev/null 2>&1 && break
  sleep 2
done

cd "$run"
java -jar schemamanager.jar upgrade > schemamanager.log 2>&1

# The same options TAK's own setenv.sh gives the server.
export IGNITE_HOME="$run"
JDK_JAVA_OPTIONS="-Dloader.path=WEB-INF/lib-provided,WEB-INF/lib,WEB-INF/classes -Djava.net.preferIPv4Stack=true -DIGNITE_UPDATE_NOTIFIER=false -DIGNITE_QUIET=true -Dio.netty.tmpdir=$run -Djava.io.tmpdir=$run -Dio.netty.native.workdir=$run"
JDK_JAVA_OPTIONS+=$(sed -n 's/^\(--add-opens=[^ ]*\)$/ \1/p' "$src/src/takserver-core/scripts/setenv.sh" | tr -d '"\n')
export JDK_JAVA_OPTIONS
java -Xmx512m -Dspring.profiles.active=config -jar takserver.war > config.log 2>&1 &
sleep 15
java -Xmx1g -Dspring.profiles.active=messaging -jar takserver.war > messaging.log 2>&1 &
for _ in $(seq 90); do
  if (exec 3<>/dev/tcp/127.0.0.1/8089) 2> /dev/null; then
    echo "TAK Server is listening on 8089"
    exit 0
  fi
  sleep 2
done
echo "TAK Server did not open 8089"; tail -50 messaging.log; exit 1
