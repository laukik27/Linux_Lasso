if [ "$1" -eq 1 ]; then
    # First install: apply rules from the next login on, for every user.
    systemctl --global enable --quiet linux-lasso.service || :
elif [ -x /usr/lib/systemd/systemd-update-helper ]; then
    # Update: restart it where it is running. Users keep their own choice.
    /usr/lib/systemd/systemd-update-helper mark-restart-user-units linux-lasso.service || :
fi
