# Lyot Filter Cookbook

Copy-pasteable filters for common noisy CLI and API responses. Add `--save NAME` to any command to keep it as a reusable shortcut (`lyot NAME`), or start any unfamiliar command by piping into `lyot try` first.

> All examples use `--stateless` so they work immediately without writing to your workspace. Drop `--stateless` and add `--save NAME` when you want to keep a filter.

---

## 1. GitHub Actions workflow runs (`gh api`)

A single 10-run `gh api` response is ~75,000 tokens because `pull_requests`, `head_repository`, and `repository` repeat on every item.

```sh
# X-ray token cost first (prints field names, never values)
gh api 'repos/cli/cli/actions/runs?per_page=10' | lyot try

# Keep only the 5 fields you need (~317 tokens instead of ~75,143)
gh api 'repos/cli/cli/actions/runs?per_page=10' | \
  lyot --stateless --stats --rows /workflow_runs --keep id,name,event,status,conclusion,created_at

# Show only failed runs and save as "gh.failed"
gh api 'repos/cli/cli/actions/runs?per_page=20' | \
  lyot --rows /workflow_runs --keep id,name,head_branch,conclusion,html_url \
       --where 'conclusion=failure' --save gh.failed

# Reuse later
gh api 'repos/cli/cli/actions/runs?per_page=20' | lyot gh.failed
```

## 2. GitHub pull requests (`gh pr list --json`)

```sh
gh pr list --limit 25 --json number,title,author,state,reviewDecision,headRefName,updatedAt,url | \
  lyot --stateless --stats --keep number,title,author.login,state,'reviewDecision?',headRefName
```

## 3. Kubernetes pods (`kubectl get pods -o json`)

`kubectl -o json` dumps full `managedFields`, volume specs, and container env arrays. Filter directly to unhealthy or crash-looping pods without missing sparse `reason` fields (`?=`):

```sh
# Inspect token distribution on your cluster output
kubectl get pods -A -o json | lyot try

# Keep pod identity, phase, and node across all namespaces
kubectl get pods -A -o json | \
  lyot --stateless --stats --rows /items \
       --keep metadata.namespace,metadata.name,status.phase,'status.hostIP?'

# Keep only non-Running pods (save as "k8s.badpods")
kubectl get pods -A -o json | \
  lyot --rows /items --keep metadata.namespace,metadata.name,status.phase,'status.reason?' \
       --where 'status.phase!=Running' --save k8s.badpods
```

## 4. Docker container inspection (`docker inspect`)

`docker inspect` outputs thousands of tokens of mounts, network bridges, and host config per container.

```sh
docker inspect $(docker ps -aq) | \
  lyot --stateless --stats --keep Name,State.Status,State.ExitCode,State.Restarting,Config.Image
```

## 5. AWS CLI (`aws ecs` / `aws ec2`)

```sh
# ECS tasks that are not RUNNING
aws ecs describe-tasks --cluster prod --tasks "$TASK_ARN" | \
  lyot --stateless --stats --rows /tasks \
       --keep taskArn,lastStatus,desiredStatus,'stoppedReason?',healthStatus

# EC2 instances summary
aws ec2 describe-instances | \
  lyot --stateless --stats --rows /Reservations/0/Instances \
       --keep InstanceId,InstanceType,State.Name,'PrivateIpAddress?'
```

## 6. Terraform plan JSON (`terraform show -json`)

```sh
terraform show -json tfplan | \
  lyot --stateless --stats --rows /resource_changes \
       --keep address,type,change.actions --where 'change.actions!=["no-op"]'
```

## 7. CI build report (included sample)

Try this right now with zero setup — shrinks `8,826 → 30` tokens (`294×` less):

```sh
curl -fsSL https://get.lyot.dev/examples/build-report.json | \
  lyot --stateless --stats --rows /failures --keep job,error --format table
```

## 8. Catching API schema drift (where `jq` silently returns `[]`)

```sh
# Upstream API renamed "status" -> "state"
echo '[{"job":"deploy","state":"failed"}]' | \
  lyot --stateless --keep job --where status=failed
# Exits 2 with:
#   E_INVALID  Missing field at row 1, condition 1.
#   No field is called "status". Did you mean "state"?
#   Fields: job, state
```

---

Have a useful recipe for another CLI or API? Open a [Filter Recipe](../../.github/ISSUE_TEMPLATE/filter_recipe.yml) or post it in [Discussions](https://github.com/AgentOSS-org/lyot/discussions).
