if [ "$1" -eq 0 ]; then
    if [ -x /usr/lib/systemd/systemd-update-helper ]; then
        /usr/lib/systemd/systemd-update-helper remove-user-units linux-lasso.service || :
    fi
    systemctl --global disable --quiet linux-lasso.service || :
fi
