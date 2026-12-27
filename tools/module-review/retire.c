/* Test the standalone host when a module requests its own destruction. */
#include <pipewire/pipewire.h>
#include <pipewire/impl-module.h>

SPA_EXPORT int pipewire__module_init(struct pw_impl_module *module, const char *args)
{
    (void)args;
    pw_impl_module_schedule_destroy(module);
    return 0;
}
