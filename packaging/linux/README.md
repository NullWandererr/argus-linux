# Argus Linux en Bazzite

Argus Linux es una versión en desarrollo del administrador de tareas Argus para Windows. Puedes ver qué procesos consumen recursos y seguir la actividad de la CPU, la memoria, los discos, las interfaces de red y las GPU para las que el controlador proporciona lecturas.

## Instalar o actualizar

Necesitas Bazzite x86-64 y Python 3. El instalador añade Argus al menú de aplicaciones de tu usuario. Puedes ejecutarlo desde el escritorio habitual, sin usar sudo.

1. Descarga el instalador `Argus-Linux-…-x86_64.run` y su archivo `.sha256`. Si recibes el ZIP de GitHub Actions, extráelo. Deja ambos archivos en una misma carpeta.
2. Abre una terminal en esa carpeta. Con un solo instalador en ella, ejecuta lo siguiente.

   ```sh
   sha256sum --check ./*.run.sha256 && sh ./*.run
   ```

3. Abre **Argus** desde el menú de aplicaciones. Para actualizar, cierra Argus y repite la instalación con la nueva descarga. Se conservan tus preferencias y tu historial.

## Generar el paquete en GitHub

En la pestaña **Actions** del fork, elige **Package Linux preview**, pulsa **Run workflow** y selecciona la rama que quieres probar. Una ejecución correcta deja el instalador y su suma en el artefacto **Argus-Linux-x86_64**. El nombre del instalador incluye la versión de la preview y los primeros ocho caracteres del commit.

El flujo se puede iniciar cuando el archivo del workflow está en la rama predeterminada del fork y GitHub Actions está habilitado.
