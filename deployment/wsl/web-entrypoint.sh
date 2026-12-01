#!/bin/sh
set -eu
myaac-entrypoint php /usr/local/bin/worldmap-menu.php
if [ "${CANARY_ENABLE_MONK_CREATION:-0}" = 1 ]; then
    cp /usr/local/share/canary-vocations.xml /canary/data/XML/vocations.xml
    php /usr/local/bin/myaac-monk.php
fi
php /var/www/html/aac cache:clear
exec "$@"
