/* S90C ARM EABI only. Opaque storage for a one-word nontrivial C++ handle. */
typedef struct { void *object; } DaliActor;
/* Actor::New constructs into uninitialized storage passed in r0. */
void _ZN4Dali5Actor3NewEv(DaliActor *out);
/* Actor copy constructor, required even for the by-value argument to Add. */
DaliActor *_ZN4Dali5ActorC1ERKS0_(DaliActor *out, const DaliActor *source);
/* Complete-object destructor. The caller owns the storage. */
DaliActor *_ZN4Dali5ActorD1Ev(DaliActor *actor);
void _ZN4Dali5Actor3AddES0_(DaliActor *parent, DaliActor *copy);
unsigned int _ZNK4Dali5Actor13GetChildCountEv(const DaliActor *actor);
void _ZN4Dali5Actor8UnparentEv(DaliActor *actor);
_Bool _ZNK4Dali10BaseHandlecvbEv(const DaliActor *actor);
