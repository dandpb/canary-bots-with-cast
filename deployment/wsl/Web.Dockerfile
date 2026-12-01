ARG MYAAC_BASE_IMAGE=otbr-myaac:latest
FROM ${MYAAC_BASE_IMAGE}
COPY deployment/web/login.php /var/www/html/login.php
COPY deployment/web/plugins/ /var/www/html/plugins/
COPY deployment/wsl/worldmap.json /var/www/html/plugins/worldmap.json
COPY deployment/wsl/web-entrypoint.sh /usr/local/bin/canary-web-entrypoint
COPY deployment/wsl/worldmap-menu.php /usr/local/bin/worldmap-menu.php
COPY data/XML/vocations.xml /usr/local/share/canary-vocations.xml
COPY deployment/wsl/myaac-monk.php /usr/local/bin/myaac-monk.php
COPY deployment/wsl/patch-myaac-monk.php /tmp/patch-myaac-monk.php
COPY deployment/wsl/patch-myaac-status.php /tmp/patch-myaac-status.php
RUN php /tmp/patch-myaac-status.php && php -l /var/www/html/system/status.php && rm /tmp/patch-myaac-status.php \
    && php /tmp/patch-myaac-monk.php && php -l /var/www/html/system/src/CreateCharacter.php && rm /tmp/patch-myaac-monk.php \
    && php -l /usr/local/bin/myaac-monk.php \
    && chgrp -R www-data /var/www/html/login.php /var/www/html/plugins \
    && chmod -R g+rX /var/www/html/login.php /var/www/html/plugins \
    && chmod +x /usr/local/bin/canary-web-entrypoint
ENTRYPOINT ["canary-web-entrypoint"]
CMD ["apache2-foreground"]
