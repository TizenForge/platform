typedef struct BinderActor BinderActor;
typedef struct BinderLabel BinderLabel;
/* The binder allocates the returned handles. Use the matching delete function. */
BinderActor *CSharp_Dali_Actor_New(void);
BinderLabel *CSharp_Dali_TextLabel_New__SWIG_0(void);
void CSharp_Dali_Actor_Add(BinderActor *parent, BinderActor *child);
unsigned int CSharp_Dali_Actor_GetChildCount(const BinderActor *actor);
void CSharp_Dali_Actor_Unparent(BinderActor *actor);
void CSharp_Dali_delete_Actor(BinderActor *actor);
void CSharp_Dali_delete_TextLabel(BinderLabel *label);
typedef const char *DaliStringCallback(const char *text);
/* Process-wide registration. Never replace a live managed runtime's callback. */
void SWIGRegisterStringCallback_NDalic(DaliStringCallback *callback);
void CSharp_Dali_Actor_SetName(BinderActor *actor, const char *text);
const char *CSharp_Dali_Actor_GetName(const BinderActor *actor);

/* Borrowed signals. Callbacks run on the DALi thread. */
typedef struct BinderApp BinderApp;
typedef struct BinderWindow BinderWindow;
typedef struct BinderTimer BinderTimer;
typedef struct BinderKey BinderKey;
typedef struct BinderSignal BinderSignal;
typedef void AppCallback(BinderApp *app);
typedef void KeyCallback(const BinderKey *key);
typedef _Bool TickCallback(void);
BinderApp *CSharp_Dali_Application_New__SWIG_0(void);
void CSharp_Dali_delete_Application(BinderApp *app);
void CSharp_Dali_Application_MainLoop__SWIG_0(BinderApp *app);
void CSharp_Dali_Application_Quit(BinderApp *app);
BinderWindow *CSharp_Dali_Application_GetWindow(BinderApp *app);
void CSharp_Dali_delete_Window(BinderWindow *window);
BinderSignal *CSharp_Dali_Application_InitSignal(BinderApp *app);
BinderSignal *CSharp_Dali_Application_TerminateSignal(BinderApp *app);
BinderSignal *CSharp_Dali_Application_PauseSignal(BinderApp *app);
BinderSignal *CSharp_Dali_Application_ResumeSignal(BinderApp *app);
void CSharp_Dali_ApplicationSignal_Connect(BinderSignal *signal, AppCallback *callback);
void CSharp_Dali_ApplicationSignal_Disconnect(BinderSignal *signal, AppCallback *callback);
BinderSignal *CSharp_Dali_Window_KeyEventSignal(BinderWindow *window);
void CSharp_Dali_KeyEventSignal_Connect(BinderSignal *signal, KeyCallback *callback);
void CSharp_Dali_KeyEventSignal_Disconnect(BinderSignal *signal, KeyCallback *callback);
const char *CSharp_Dali_Key_keyPressedName_get(const BinderKey *key);
int CSharp_Dali_Key_state_get(const BinderKey *key);
BinderTimer *CSharp_Dali_Timer_New(unsigned int ms);
void CSharp_Dali_delete_Timer(BinderTimer *timer);
void CSharp_Dali_Timer_Start(BinderTimer *timer);
void CSharp_Dali_Timer_Stop(BinderTimer *timer);
BinderSignal *CSharp_Dali_Timer_TickSignal(BinderTimer *timer);
void CSharp_Dali_TimerSignalType_Connect(BinderSignal *signal, TickCallback *callback);
void CSharp_Dali_TimerSignalType_Disconnect(BinderSignal *signal, TickCallback *callback);
typedef struct BinderColor BinderColor;
BinderColor *CSharp_Dali_new_Vector4__SWIG_1(float r,float g,float b,float a);
void CSharp_Dali_delete_Vector4(BinderColor *color);
void CSharp_Dali_Window_SetBackgroundColor(BinderWindow *window, BinderColor *color);

/* Toolkit handles and sibling types derive from Actor at offset zero. */
typedef struct BinderVector BinderVector;
typedef struct BinderMap BinderMap;
typedef struct BinderValue BinderValue;
typedef struct BinderAnimation BinderAnimation;
typedef struct BinderProperty BinderProperty;
typedef struct BinderAlpha BinderAlpha;
BinderActor *CSharp_Dali_View_New(void);
BinderActor *CSharp_Dali_ImageView_New__SWIG_0(void);
void CSharp_Dali_delete_View(BinderActor *actor);
void CSharp_Dali_delete_ImageView(BinderActor *actor);
void CSharp_Dali_ImageView_SetImage__SWIG_1(BinderActor *actor, const char *path);
_Bool CSharp_Dali_IsResourceReady(BinderActor *control);
void CSharp_Dali_Window_Add(BinderWindow *window, BinderActor *actor);
BinderActor *CSharp_Dali_new_Actor__SWIG_1(const BinderActor *actor);
BinderActor *CSharp_Dali_Actor_GetParent(BinderActor *actor);
_Bool CSharp_Dali_BaseHandle_EqualTo(BinderActor *left, BinderActor *right);
void CSharp_Dali_Actor_SetVisible(BinderActor *actor, _Bool visible);
void CSharp_Dali_Actor_SetSize__SWIG_0(BinderActor *actor, float w, float h);
void CSharp_Dali_Actor_SetPosition__SWIG_0(BinderActor *actor, float x, float y);
void CSharp_Dali_Actor_SetAnchorPoint(BinderActor *actor, BinderVector *point);
void CSharp_Dali_Actor_SetParentOrigin(BinderActor *actor, BinderVector *point);
BinderVector *CSharp_Dali_new_Vector3__SWIG_1(float x, float y, float z);
void CSharp_Dali_delete_Vector3(BinderVector *vector);
void CSharp_Dali_Handle_SetProperty(BinderActor *actor, int index, BinderValue *value);
int CSharp_Dali_TextLabel_Property_TEXT_get(void);
int CSharp_Dali_TextLabel_Property_TEXT_COLOR_get(void);
int CSharp_TextLabel_Property_PIXEL_SIZE_get(void);
int CSharp_Dali_View_Property_BACKGROUND_get(void);
int CSharp_Dali_Actor_Property_POSITION_get(void);
int CSharp_Dali_Actor_Property_SIZE_get(void);
BinderValue *CSharp_Dali_new_Property_Value__SWIG_3(float value);
BinderValue *CSharp_Dali_new_Property_Value__SWIG_5(BinderVector *value);
BinderValue *CSharp_Dali_new_Property_Value__SWIG_6(BinderColor *value);
BinderValue *CSharp_Dali_new_Property_Value__SWIG_12(const char *value);
BinderValue *CSharp_Dali_new_Property_Value__SWIG_15(BinderMap *value);
void CSharp_Dali_delete_Property_Value(BinderValue *value);
BinderMap *CSharp_Dali_new_Property_Map__SWIG_0(void);
BinderValue *CSharp_Dali_new_Property_Value__SWIG_2(int value);
int CSharp_Dali_VISUAL_PROPERTY_TYPE_get(void);
int CSharp_Dali_COLOR_VISUAL_MIX_COLOR_get(void);
void CSharp_Dali_Property_Map_Insert__SWIG_2(BinderMap *map, int key, BinderValue *value);
void CSharp_Dali_delete_Property_Map(BinderMap *map);
BinderAnimation *CSharp_Dali_Animation_New(float duration);
BinderProperty *CSharp_Dali_new_Property__SWIG_0(BinderActor *actor, int index);
BinderAlpha *CSharp_Dali_new_AlphaFunction__SWIG_1(int function);
void CSharp_Dali_Animation_AnimateTo__SWIG_1(BinderAnimation *animation, BinderProperty *property, BinderValue *target, BinderAlpha *alpha);
void CSharp_Dali_Animation_Play(BinderAnimation *animation);
void CSharp_Dali_Animation_Stop(BinderAnimation *animation);
void CSharp_Dali_delete_AlphaFunction(BinderAlpha *alpha);
void CSharp_Dali_delete_Property(BinderProperty *property);
void CSharp_Dali_delete_Animation(BinderAnimation *animation);

/* Process-wide exception slots in the S90C SWIG runtime. */
typedef void BinderException(const char *message);
typedef void BinderArgumentException(const char *message, const char *argument);
void SWIGRegisterExceptionCallbacks_NDalic(
    BinderException *application, BinderException *arithmetic, BinderException *divide,
    BinderException *index, BinderException *cast, BinderException *operation,
    BinderException *io, BinderException *null_reference, BinderException *memory,
    BinderException *overflow, BinderException *system);
void SWIGRegisterExceptionArgumentCallbacks_NDalic(
    BinderArgumentException *invalid, BinderArgumentException *null_argument,
    BinderArgumentException *range);
_Bool CSharp_Dali_BaseHandle_HasBody(BinderActor *actor);
