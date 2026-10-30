These are unexecuted, schema-shaped example payloads, not claimed live captures.
The shapes are pinned to Symfony FrameworkBundle release-tag sources:

- [v7.4.0 JsonDescriptor](https://github.com/symfony/framework-bundle/blob/v7.4.0/Console/Descriptor/JsonDescriptor.php): `describeContainerServices`, `getContainerDefinitionData`, `getContainerAliasData`, `describeValue`, `describeContainerParameters` and `sortParameters`.
- [v5.4.0 JsonDescriptor](https://github.com/symfony/framework-bundle/blob/v5.4.0/Console/Descriptor/JsonDescriptor.php): the same services envelope, without arguments unless requested, and without newer deprecation/usages fields.
- [v7.4.0 ContainerDebugCommand](https://github.com/symfony/framework-bundle/blob/v7.4.0/Command/ContainerDebugCommand.php): separate services, hidden and parameters options.

PHP empty maps initialized as arrays serialize as `[]`; nonempty sections become
JSON objects. The descriptor's XOR filter makes `--show-hidden` hidden-only in
both releases, so it is combined with the ordinary listing. Definition references
use `{type: service, id: ...}`; parameter-bag objects remain ordinary data.
Runtime shared/deprecation/file/calls/usages and arbitrary literal parameter kinds
are retained in raw metadata even where the existing static model has no field.
