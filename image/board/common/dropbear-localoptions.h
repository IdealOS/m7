/* Appended to dropbear's localoptions.h (BR2_PACKAGE_DROPBEAR_LOCALOPTIONS_FILE).
 * The PATH root gets for `ssh pi CMD`, which reads no profile: deployed
 * programs in /opt/moxon/bin (tools/deploy-to-pi) come before the image's
 * own, as they do for the services session starts. Other users get
 * BR2_SYSTEM_DEFAULT_PATH, which has /opt/moxon/bin first too. */
#define DEFAULT_ROOT_PATH "/opt/moxon/bin:/usr/sbin:/usr/bin:/sbin:/bin"
