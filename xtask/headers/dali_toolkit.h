/* S90C ARM EABI only. A TextLabel derives from Actor at offset zero. */
typedef struct { void *object; } DaliLabel;
/* TextLabel::New constructs into caller storage. */
void _ZN4Dali7Toolkit9TextLabel3NewEv(DaliLabel *out);
/* Complete-object destructor. The caller owns the storage. */
DaliLabel *_ZN4Dali7Toolkit9TextLabelD1Ev(DaliLabel *label);
