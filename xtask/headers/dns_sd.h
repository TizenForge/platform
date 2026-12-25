/* tizenforge declares these functions of libdns_sd, the client library of the mDNS daemon. The Tizen repositories have no
 * header for it. The interface comes from Bonjour and is stable: the TVs with Tizen 4.0 to 10.0 have the same
 * functions. The library of Avahi on a PC has no DNSServiceGetAddrInfo. */

#include <stdint.h>
#include <sys/socket.h>

typedef struct _DNSServiceRef_t *DNSServiceRef;
typedef uint32_t DNSServiceFlags;
typedef uint32_t DNSServiceProtocol;
typedef int32_t DNSServiceErrorType;

/* A reply adds a result. Without this flag the result is gone. */
#define kDNSServiceFlagsAdd 0x2
#define kDNSServiceProtocol_IPv4 0x1
#define kDNSServiceErr_Unsupported (-65544)
/* The mDNS daemon does not run. */
#define kDNSServiceErr_ServiceNotRunning (-65563)

typedef void (*DNSServiceBrowseReply)(DNSServiceRef service, DNSServiceFlags flags, uint32_t interface,
    DNSServiceErrorType error, const char *name, const char *type, const char *domain, void *context);
typedef void (*DNSServiceResolveReply)(DNSServiceRef service, DNSServiceFlags flags, uint32_t interface,
    DNSServiceErrorType error, const char *full_name, const char *host, uint16_t port, uint16_t txt_length,
    const unsigned char *txt, void *context);
typedef void (*DNSServiceGetAddrInfoReply)(DNSServiceRef service, DNSServiceFlags flags, uint32_t interface,
    DNSServiceErrorType error, const char *host, const struct sockaddr *address, uint32_t ttl, void *context);
typedef void (*DNSServiceRegisterReply)(DNSServiceRef service, DNSServiceFlags flags, DNSServiceErrorType error,
    const char *name, const char *type, const char *domain, void *context);

/* Searches the services of a type, for example `_http._tcp`. A null domain is the default. */
DNSServiceErrorType DNSServiceBrowse(DNSServiceRef *service, DNSServiceFlags flags, uint32_t interface, const char *type,
    const char *domain, DNSServiceBrowseReply reply, void *context);

/* Gives the host, the port and the TXT record of a service. The port has the network byte order. */
DNSServiceErrorType DNSServiceResolve(DNSServiceRef *service, DNSServiceFlags flags, uint32_t interface, const char *name,
    const char *type, const char *domain, DNSServiceResolveReply reply, void *context);

/* Gives the addresses of a host. */
DNSServiceErrorType DNSServiceGetAddrInfo(DNSServiceRef *service, DNSServiceFlags flags, uint32_t interface,
    DNSServiceProtocol protocol, const char *host, DNSServiceGetAddrInfoReply reply, void *context);

/* Announces a service until DNSServiceRefDeallocate. The port has the network byte order. */
DNSServiceErrorType DNSServiceRegister(DNSServiceRef *service, DNSServiceFlags flags, uint32_t interface, const char *name,
    const char *type, const char *domain, const char *host, uint16_t port, uint16_t txt_length, const void *txt,
    DNSServiceRegisterReply reply, void *context);

/* The socket of the connection to the daemon. It is readable when a reply waits. */
int DNSServiceRefSockFD(DNSServiceRef service);

/* Reads the replies and calls the callbacks on this thread. Blocks when no reply waits. */
DNSServiceErrorType DNSServiceProcessResult(DNSServiceRef service);

/* Ends the operation. */
void DNSServiceRefDeallocate(DNSServiceRef service);
