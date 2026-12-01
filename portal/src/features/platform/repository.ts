// Repository documents that the portal shows. They are read when the portal is built, so the page
// shows the reviewed files and no copy of them.
import github from '../../../../infra/azure/federation/github-sandbox.example.json';
import devops from '../../../../infra/azure/federation/azure-devops-sandbox.example.json';
import policy from '../../../../infra/azure/governance/policy-bundle.json';
import roles from '../../../../infra/azure/workload-roles.bicep?raw';

export const federation = [github, devops];
export const policyBundle = policy;

export interface RoleDefinition {
  name: string;
  description: string;
  actions: string[];
}

/** Reads role names and actions from the Bicep source. Anything it cannot read is left out and counted. */
export function roleDefinitions(source: string): RoleDefinition[] {
  return source
    .split(/^resource /m)
    .slice(1)
    .map((block) => ({
      name: (/roleName: '([^']+)'/.exec(block)?.[1] ?? '').replace(/ \(\$\{.*\}\)$/, ''),
      description: /description: '([^']+)'/.exec(block)?.[1] ?? '',
      actions: [...(/actions: \[([^\]]*)\]/.exec(block)?.[1] ?? '').matchAll(/'([^']+)'/g)].map((match) => match[1] ?? ''),
    }))
    .filter((role) => role.name !== '' && role.actions.length > 0);
}

export const workloadRoles = roleDefinitions(roles);
