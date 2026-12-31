// Keep the Linux-PAM ABI and ownership of the conversation replies in C.
#define _GNU_SOURCE
#include <errno.h>
#include <pwd.h>
#include <security/pam_appl.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

struct attempt {
    const char *password;
    int prompted;
};

static int converse(int n, const struct pam_message **messages,
                    struct pam_response **out, void *data) {
    struct attempt *attempt = data;
    int prompt = -1;
    if (n <= 0 || n > PAM_MAX_NUM_MSG) return PAM_CONV_ERR;
    for (int i = 0; i < n; ++i) {
        switch (messages[i]->msg_style) {
        case PAM_TEXT_INFO:
        case PAM_ERROR_MSG:
            break;
        case PAM_PROMPT_ECHO_OFF:
            // Never send a password to a second prompt (e.g. OTP) or echo it.
            if (attempt->prompted || prompt != -1) return PAM_CONV_ERR;
            prompt = i;
            break;
        default:
            return PAM_CONV_ERR;
        }
    }
    struct pam_response *responses = calloc(n, sizeof(*responses));
    if (!responses) return PAM_BUF_ERR;
    if (prompt >= 0) {
        responses[prompt].resp = strdup(attempt->password);
        if (!responses[prompt].resp) {
            free(responses);
            return PAM_BUF_ERR;
        }
        attempt->prompted = 1;
    }
    *out = responses; // PAM takes ownership and clears the response.
    return PAM_SUCCESS;
}

int spacelock_authenticate(const char *password) {
    if (!*password || getuid() != geteuid() || getgid() != getegid()) return 0;
    struct passwd entry, *user = NULL;
    char buf[16384];
    if (getpwuid_r(getuid(), &entry, buf, sizeof(buf), &user) || !user) return 0;

    struct attempt attempt = { password, 0 };
    struct pam_conv conv = { converse, &attempt };
    pam_handle_t *pam = NULL;
    const char *service = "spacelock";
    if (access("/etc/pam.d/spacelock", F_OK) != 0) {
        if (errno != ENOENT) return 0;
        service = "login";
    }
    if (pam_start(service, user->pw_name, &conv, &pam) != PAM_SUCCESS) return 0;
    int status = pam_authenticate(pam, PAM_DISALLOW_NULL_AUTHTOK);
    const void *name = NULL;
    int success = status == PAM_SUCCESS && attempt.prompted &&
                  pam_get_item(pam, PAM_USER, &name) == PAM_SUCCESS &&
                  name && strcmp(name, user->pw_name) == 0;
    return pam_end(pam, status) == PAM_SUCCESS && success;
}
